//! Optional, bounded exchanges independent of fleet history and checkpoints.
//! No MCP data precedes the peer's acknowledgement and proof on this tunnel.
use super::{Fleet, Message, plan};
use crate::{
    control::fleet::{
        FleetId, MemberId,
        removal::{self, PROOF_LEN},
    },
    desktop::{connect, keys::Keys},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sheprd_mcp::gateway::{Broker, Config, Error, Grant, Record, Result, Settings, TokenId};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    runtime::Handle,
    sync::Semaphore,
};

pub(crate) const PURPOSE_MCP: u8 = 5;
const MCP_LEVEL: u8 = 2;
const CONDITIONAL_REFRESH_LEVEL: u8 = 3;
const ACK: &[u8] = b"sheprd-mcp-v1";
const MAX: usize = 1_048_576;
const TIMEOUT: Duration = Duration::from_secs(25);
static INBOUND: Semaphore = Semaphore::const_new(4);
static OUTBOUND: Semaphore = Semaphore::const_new(4);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Request {
    Sync(Vec<Record>),
    Token {
        key: String,
        // Keep ordinary requests compatible with v1 peers. A legacy retry
        // cannot identify a rejected token, so return the current grant.
        retry: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rejected: Option<TokenId>,
    },
}
impl Request {
    // Called after the handshake, once for each peer. A previous peer
    // may have taken the full timeout or changed the local server list.
    fn prepare(
        self,
        settings: &Settings,
        id: FleetId,
        me: MemberId,
        peer: MemberId,
    ) -> Result<Self> {
        if !enabled(settings, id, me) {
            return Err(Error::Home);
        }
        match self {
            Self::Sync(_) => Ok(Self::Sync(records(settings))),
            Self::Token { ref key, .. } => {
                let home = peer.to_string();
                if !settings.active().any(|r| {
                    r.shared
                        && r.server.enabled
                        && r.server.auth == sheprd_mcp::gateway::Auth::Oauth
                        && r.home == home
                        && settings.trusted(r)
                        && r.key().is_ok_and(|k| k == *key)
                }) {
                    return Err(Error::Home);
                }
                Ok(self)
            }
        }
    }

    fn for_level(mut self, level: u8) -> Result<Self> {
        if level < MCP_LEVEL {
            return Err(Error::Home);
        }
        // Level 2 decoders reject unknown fields. Ask for their current
        // grant, never for an unconditional rotation after a delayed 401.
        if level < CONDITIONAL_REFRESH_LEVEL
            && let Self::Token { rejected, .. } = &mut self
        {
            *rejected = None;
        }
        Ok(self)
    }
}
#[derive(Serialize, Deserialize)]
enum Reply {
    Records(Vec<Record>, Vec<String>),
    Token(Grant),
    Denied,
}

async fn read<T: DeserializeOwned>(io: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let length = io.read_u32().await? as usize;
    if length > MAX {
        return Err(Error::Limit);
    }
    let mut bytes = vec![0; length];
    io.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}
async fn write(io: &mut (impl AsyncWrite + Unpin), value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX {
        return Err(Error::Limit);
    }
    io.write_u32(bytes.len() as u32).await?;
    io.write_all(&bytes).await?;
    io.flush().await?;
    Ok(())
}
/// Timestamps stay on the observing computer. Only the IDs of recently
/// successful shared targets travel, never the command, call or user.
#[derive(Debug, Default)]
pub(super) struct Activity {
    local: BTreeMap<String, Instant>,
    peers: BTreeMap<MemberId, (Instant, Vec<String>)>,
}
impl Activity {
    fn observe(&mut self, key: String, success: bool) {
        self.local
            .retain(|_, at| at.elapsed() < Duration::from_secs(600));
        self.local.remove(&key);
        if success && self.local.len() < 256 {
            self.local.insert(key, Instant::now());
        }
    }
    fn report(&self, records: &[Record]) -> Vec<String> {
        records
            .iter()
            .filter(|r| !r.deleted && r.shared && r.server.enabled)
            .filter_map(|r| r.key().ok())
            .filter(|k| {
                self.local
                    .get(k)
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(600))
            })
            .collect()
    }
}
fn current(fleet: &Fleet, id: FleetId, peer: MemberId) -> bool {
    plan(fleet).is_some_and(|p| p.fleet == id && p.peers.contains_key(&peer))
}
fn enabled(settings: &Settings, id: FleetId, me: MemberId) -> bool {
    settings.sync && settings.fleet == id.to_string() && settings.member == me.to_string()
}
fn records(settings: &Settings) -> Vec<Record> {
    settings
        .servers
        .iter()
        .filter(|r| r.shared)
        .cloned()
        .collect()
}
fn merge(fleet: &Fleet, id: FleetId, peer: MemberId, incoming: Vec<Record>) -> Result<Vec<Record>> {
    let cfg = Config::local()?;
    cfg.edit(|s| {
        if !enabled(s, id, fleet.me()) || !current(fleet, id, peer) {
            return Err(Error::Home);
        }
        s.merge(incoming)?;
        Ok(records(s))
    })
}
pub(crate) async fn serve(
    fleet: Arc<Fleet>,
    peer: MemberId,
    hash: &[u8; 32],
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
) {
    let Ok(_permit) = INBOUND.try_acquire() else {
        return;
    };
    let Some(id) = plan(&fleet).map(|p| p.fleet) else {
        return;
    };
    let _ = tokio::time::timeout(TIMEOUT, async {
        if !current(&fleet, id, peer) {
            return Err(Error::Home);
        }
        io.write_all(ACK).await?;
        io.write_all(&removal::prove(fleet.key(), hash)).await?;
        io.flush().await?;
        let request = read::<Request>(io).await?;
        let f = fleet.clone();
        let reply = tokio::task::spawn_blocking(move || -> Result<Reply> {
            if !current(&f, id, peer) {
                return Err(Error::Home);
            }
            match request {
                Request::Sync(incoming) => {
                    let records = merge(&f, id, peer, incoming)?;
                    let recent = f.peers.shared().mcp.report(&records);
                    Ok(Reply::Records(records, recent))
                }
                Request::Token { key, rejected, .. } => {
                    let config = Config::local()?;
                    if !enabled(&config.read()?, id, f.me()) {
                        return Err(Error::Home);
                    }
                    Ok(Reply::Token(config.grant(
                        &id.to_string(),
                        &key,
                        rejected,
                    )?))
                }
            }
        })
        .await
        .map_err(|_| Error::Remote)?
        .unwrap_or(Reply::Denied);
        if !current(&fleet, id, peer) {
            return Err(Error::Home);
        }
        write(io, &reply).await
    })
    .await;
}
async fn exchange(fleet: &Fleet, id: FleetId, peer: MemberId, request: Request) -> Result<Reply> {
    let _permit = OUTBOUND.try_acquire().map_err(|_| Error::Limit)?;
    tokio::time::timeout(TIMEOUT, async {
        let record = plan(fleet)
            .filter(|p| p.fleet == id)
            .and_then(|mut p| p.peers.remove(&peer))
            .ok_or(Error::Home)?;
        let dir = fleet.state_dir().to_owned();
        let keys = tokio::task::spawn_blocking(move || Keys::load_or_create(&dir))
            .await
            .map_err(|_| Error::Home)?
            .map_err(|_| Error::Home)?;
        // A relayed roster entry alone is insufficient. Ask for a direct Hello
        // if the home host isn't our anchor and we have never spoken to it.
        let direct = fleet.peers.shared().direct.get(&peer).copied();
        if direct.is_none() {
            let (_connection, mut probe) = connect::open_record(&record, &keys)
                .await
                .map_err(|_| Error::Home)?;
            let mut opening = vec![removal::PURPOSE_FOLLOW];
            opening.extend_from_slice(&removal::prove(fleet.key(), &probe.hash));
            probe.io.write_all(&opening).await?;
            let Ok(Message::Hello { level, .. }) = super::read(&mut probe.io).await else {
                return Err(Error::Home);
            };
            fleet.peers.heard(peer, level);
        }
        let level = fleet
            .peers
            .shared()
            .direct
            .get(&peer)
            .copied()
            .ok_or(Error::Home)?;
        let request = request.for_level(level)?;
        let (_connection, mut tunnel) = connect::open_record(&record, &keys)
            .await
            .map_err(|_| Error::Home)?;
        let mut opening = vec![PURPOSE_MCP];
        opening.extend_from_slice(&removal::prove(fleet.key(), &tunnel.hash));
        tunnel.io.write_all(&opening).await?;
        let mut ack = [0; ACK.len()];
        tunnel.io.read_exact(&mut ack).await?;
        if ack != ACK {
            return Err(Error::Home);
        }
        let mut proof = [0; PROOF_LEN];
        tunnel.io.read_exact(&mut proof).await?;
        if !current(fleet, id, peer)
            || !fleet.inner().log.as_ref().is_some_and(|l| {
                l.fleet() == id && removal::proves(l.state(), &peer, &tunnel.hash, &proof)
            })
        {
            return Err(Error::Home);
        }
        let me = fleet.me();
        let request = tokio::task::spawn_blocking(move || {
            request.prepare(&Config::local()?.read()?, id, me, peer)
        })
        .await
        .map_err(|_| Error::Remote)??;
        if !current(fleet, id, peer) {
            return Err(Error::Home);
        }
        write(&mut tunnel.io, &request).await?;
        read(&mut tunnel.io).await
    })
    .await
    .map_err(|_| Error::Timeout)?
}

struct Home {
    fleet: Arc<Fleet>,
    runtime: Handle,
}
impl Broker for Home {
    fn observed(&self, key: String, success: bool) {
        self.fleet.peers.shared().mcp.observe(key, success);
    }
    fn recent(&self, fleet: &str) -> BTreeMap<String, Vec<String>> {
        let mut result = BTreeMap::<String, Vec<String>>::new();
        let Some(plan) = plan(&self.fleet).filter(|p| p.fleet.to_string() == fleet) else {
            return result;
        };
        let peers = self.fleet.peers.shared();
        for (peer, (at, keys)) in &peers.mcp.peers {
            if at.elapsed() < Duration::from_secs(90)
                && let Some(record) = plan.peers.get(peer)
            {
                for key in keys {
                    result
                        .entry(key.clone())
                        .or_default()
                        .push(record.computer.clone());
                }
            }
        }
        result
    }
    fn current(&self, fleet: &str, home: &str) -> bool {
        FleetId::from_hex(fleet)
            .zip(MemberId::from_hex(home))
            .is_some_and(|(id, peer)| current(&self.fleet, id, peer))
    }
    fn fetch(
        &self,
        fleet: &str,
        home: &str,
        key: String,
        rejected: Option<TokenId>,
    ) -> Result<Grant> {
        let id = FleetId::from_hex(fleet).ok_or(Error::Home)?;
        let peer = MemberId::from_hex(home).ok_or(Error::Home)?;
        match self.runtime.block_on(exchange(
            &self.fleet,
            id,
            peer,
            Request::Token {
                key,
                retry: false,
                rejected,
            },
        ))? {
            Reply::Token(token) => Ok(token),
            _ => Err(Error::SignIn),
        }
    }
}
pub(crate) fn start(fleet: Option<Arc<Fleet>>) {
    let runtime = Handle::current();
    if let Some(f) = fleet.clone() {
        tokio::spawn(run(f));
    }
    tokio::task::spawn_blocking(move || {
        let result = Config::local().and_then(|config| {
            let config = match fleet {
                Some(fleet) => config.with_broker(Arc::new(Home { fleet, runtime })),
                None => config,
            };
            sheprd_mcp::gateway::listen(config)
        });
        if let Err(error) = result {
            tracing::warn!(%error,"could not start MCP gateway");
        }
    });
}
async fn run(fleet: Arc<Fleet>) {
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let Some(plan) = plan(&fleet) else { continue };
        let id = plan.fleet;
        let me = fleet.me();
        let binding = fleet.clone();
        let Ok(Ok(())) = tokio::task::spawn_blocking(move || -> Result<()> {
            let cfg = Config::local()?;
            let settings = cfg.read()?;
            if !settings.sync {
                return Err(Error::Home);
            }
            if !enabled(&settings, id, me) {
                cfg.edit(|s| {
                    if super::plan(&binding).is_none_or(|p| p.fleet != id) || binding.me() != me {
                        return Err(Error::Home);
                    }
                    s.bind_fleet(id.to_string(), me.to_string())
                })?;
            }
            Ok(())
        })
        .await
        else {
            continue;
        };
        // A fleet anchor can have MCP sync off. Also contact online peers
        // learned through the roster. exchange requires their own Hello.
        let peers: Vec<_> = {
            let shared = fleet.peers.shared();
            plan.peers
                .keys()
                .filter(|peer| {
                    shared
                        .direct
                        .get(peer)
                        .or_else(|| shared.levels.get(peer))
                        .is_some_and(|v| *v >= MCP_LEVEL)
                })
                .copied()
                .collect()
        };
        for peer in peers {
            let Ok(Reply::Records(incoming, recent)) =
                exchange(&fleet, id, peer, Request::Sync(Vec::new())).await
            else {
                continue;
            };
            let f = fleet.clone();
            if recent.len() > 32 || recent.iter().any(|key| key.len() > 128) {
                continue;
            }
            let Ok(Ok(records)) =
                tokio::task::spawn_blocking(move || merge(&f, id, peer, incoming)).await
            else {
                continue;
            };
            let known: Vec<_> = records
                .iter()
                .filter(|r| !r.deleted)
                .filter_map(|r| r.key().ok())
                .filter(|key| recent.contains(key))
                .collect();
            let mut shared = fleet.peers.shared();
            shared
                .mcp
                .peers
                .retain(|peer, _| plan.peers.contains_key(peer));
            shared.mcp.peers.insert(peer, (Instant::now(), known));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn each_peer_uses_current_settings_after_the_handshake() {
        let id = FleetId([1; 32]);
        let me = MemberId([2; 32]);
        let peer = MemberId([3; 32]);
        let mut s = Settings {
            sync: true,
            ..Default::default()
        };
        s.bind_fleet(id.to_string(), me.to_string()).unwrap();
        let mut r = Record::new(sheprd_mcp::gateway::Server {
            name: "issues".into(),
            url: Some("https://example.org/mcp".into()),
            enabled: true,
            auth: sheprd_mcp::gateway::Auth::Oauth,
            ..Default::default()
        });
        r.shared = true;
        r.home = peer.to_string();
        s.put(None, r).unwrap();
        let captured = records(&s);
        let sync = || Request::Sync(captured.clone());
        let token = || Request::Token {
            key: captured[0].key().unwrap(),
            retry: false,
            rejected: None,
        };
        assert!(token().prepare(&s, id, me, peer).is_ok());
        s.sync = false;
        assert!(sync().prepare(&s, id, me, peer).is_err());
        assert!(token().prepare(&s, id, me, peer).is_err());
        s.sync = true;
        s.servers[0].server.enabled = false;
        assert!(matches!(sync().prepare(&s,id,me,peer),Ok(Request::Sync(v)) if v == s.servers));
        assert!(token().prepare(&s, id, me, peer).is_err());
        s.bind_fleet(FleetId([4; 32]).to_string(), me.to_string())
            .unwrap();
        assert!(sync().prepare(&s, id, me, peer).is_err());
        assert!(records(&s).is_empty());
    }

    #[test]
    fn old_computers_can_join_large_fleets_without_mcp() {
        let peers = super::super::Peers::default();
        let member = MemberId([7; 32]);
        peers.heard(member, 1);
        assert!(peers.behind([member]).is_empty());
        assert!(peers.shared().direct[&member] < MCP_LEVEL);
        peers.heard(member, crate::control::fleet::exchange::LEVEL);
        assert!(peers.shared().direct[&member] >= MCP_LEVEL);
    }

    #[test]
    fn rejected_grant_fingerprint_is_only_sent_to_capable_homes() {
        use serde_json::json;
        let old = json!({"Token":{"key":"server","retry":false}});
        let fingerprint = vec![7_u8; 32];
        let current = json!({"Token":{"key":"server","retry":false,"rejected":fingerprint}});
        let encode = |level| {
            let request: Request = serde_json::from_value(current.clone()).unwrap();
            serde_json::to_value(request.for_level(level).unwrap()).unwrap()
        };
        assert_eq!(encode(MCP_LEVEL), old);
        assert_eq!(encode(crate::control::fleet::exchange::LEVEL), current);
        let legacy: Request =
            serde_json::from_value(json!({"Token":{"key":"server","retry":true}})).unwrap();
        assert!(matches!(legacy, Request::Token { rejected: None, .. }));
    }

    #[test]
    fn reports_only_successful_shared_targets_and_forgets_failures() {
        let mut activity = Activity::default();
        let mut r = Record::new(sheprd_mcp::gateway::Server {
            name: "tools".into(),
            enabled: true,
            command: Some("tool".into()),
            ..Default::default()
        });
        let key = r.key().unwrap();
        activity.observe(key.clone(), true);
        assert!(activity.report(std::slice::from_ref(&r)).is_empty());
        r.shared = true;
        assert_eq!(
            activity.report(std::slice::from_ref(&r)),
            std::slice::from_ref(&key)
        );
        activity.observe(key, false);
        assert!(activity.report(&[r]).is_empty());
    }

    #[tokio::test]
    async fn refuses_oversize_and_malformed_frames_before_merging() {
        let oversized = u32::MAX.to_be_bytes();
        assert!(matches!(
            read::<Request>(&mut oversized.as_slice()).await,
            Err(Error::Limit)
        ));
        let mut malformed = &b"\0\0\0\x02{}"[..];
        assert!(read::<Request>(&mut malformed).await.is_err());
        let mut bytes = Vec::new();
        write(&mut bytes, &Request::Sync(vec![])).await.unwrap();
        assert!(
            matches!(read::<Request>(&mut bytes.as_slice()).await, Ok(Request::Sync(v)) if v.is_empty())
        );
    }
}
