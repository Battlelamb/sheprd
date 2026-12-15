//! Automatic discovery across connected Sheprd hosts. The desktop intersects
//! fingerprints, including between two remotes. Receivers reconstruct labels
//! from their own checkout only. Imported signals can never be re-exported.
use super::{Action, Activity, LIFETIME, Member};
use crate::{Error, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path, time::Duration};
use uuid::Uuid;

pub const MAX_BYTES: usize = 192 * 1024;
const LIMIT: usize = 512;
pub(super) const LEASE: i64 = 60;

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Kind {
    Plan,
    Edit,
    Commit(u32),
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Agent {
    Codex,
    Claude,
    Gemini,
    Other,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signal {
    host: Uuid,
    chat: Uuid,
    agent: Agent,
    branch: Uuid,
    file: Uuid,
    symbol: Option<Uuid>,
    kind: Kind,
    age: u16,
}

fn hash(scope: Uuid, value: &str) -> Uuid {
    Uuid::new_v5(&scope, value.as_bytes())
}

pub(super) fn file_key(project: Uuid, path: &str) -> Uuid {
    hash(project, &path.replace(std::path::MAIN_SEPARATOR, "/"))
}

fn signal(host: Uuid, project: Uuid, event: &Activity) -> Option<Signal> {
    let kind = match &event.action {
        Action::Active => return None,
        Action::Plan => Kind::Plan,
        Action::Edit => Kind::Edit,
        Action::Commit(id) => Kind::Commit(u32::from_str_radix(id.get(..8)?, 16).ok()?),
    };
    let file = file_key(project, &event.path);
    Some(Signal {
        host,
        chat: hash(host, &event.member.chat),
        agent: match event.member.agent.to_ascii_lowercase().as_str() {
            "codex" => Agent::Codex,
            "claude" => Agent::Claude,
            "gemini" => Agent::Gemini,
            _ => Agent::Other,
        },
        branch: hash(project, &event.member.branch),
        file,
        symbol: event.symbol.as_ref().map(|s| hash(file, s)),
        kind,
        age: 0,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    sender: Uuid,
    serial: i64,
    signals: Vec<Signal>,
}

impl Snapshot {
    pub fn is_empty(&self) -> bool {
        self.signals.is_empty()
    }

    /// Each receiver sees only direct matches. Never infer A–C from A–B–C.
    pub fn for_host<'a>(&self, target: &Self, sources: impl Iterator<Item = &'a Self>) -> Self {
        let mut files = HashMap::<_, Vec<_>>::new();
        for s in &target.signals {
            files.entry(s.file).or_default().push(s.symbol);
        }
        let mut signals = Vec::new();
        for source in sources.filter(|s| s.sender != target.sender) {
            for s in &source.signals {
                if files.get(&s.file).is_some_and(|symbols| {
                    s.symbol.is_none() || symbols.contains(&None) || symbols.contains(&s.symbol)
                }) {
                    signals.push(s.clone());
                }
            }
        }
        signals.sort_by_key(|s| s.age);
        signals.truncate(LIMIT);
        Self {
            sender: self.sender,
            serial: self.serial,
            signals,
        }
    }
}

/// A pull returns this host's observations. A delivery replaces only this
/// desktop's previous matches, even if multiple desktops reach the same host.
#[derive(Serialize, Deserialize)]
pub enum Exchange {
    PullV1,
    LocalV1(Snapshot),
    DeliverV1(Snapshot),
    AckV1,
}

impl Exchange {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let data = serde_json::to_vec(self)?;
        if data.len() > MAX_BYTES {
            return Err(Error::PodExchange);
        }
        Ok(data)
    }

    pub fn decode(data: &[u8]) -> Result<Self> {
        if data.len() > MAX_BYTES {
            return Err(Error::PodExchange);
        }
        let message = serde_json::from_slice(data)?;
        if let Self::LocalV1(s) | Self::DeliverV1(s) = &message
            && (s.serial < 1
                || s.signals.len() > LIMIT
                || s.signals.iter().any(|row| {
                    i64::from(row.age) > LIFETIME
                        || (matches!(message, Self::LocalV1(_)) && row.host != s.sender)
                }))
        {
            return Err(Error::PodExchange);
        }
        Ok(message)
    }
}

pub struct Network {
    db: Connection,
    id: Uuid,
}

impl Network {
    pub fn open() -> Result<Self> {
        let state = sheprd_client::local_path::state_dir().ok_or(Error::NoStateDirectory)?;
        Self::at(&state.join("pods/network.sqlite3"))
    }

    pub fn at(path: &Path) -> Result<Self> {
        sheprd_client::private_file::prepare(path)?;
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_millis(15))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS identity (id TEXT PRIMARY KEY, serial INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS outgoing (chat TEXT, at INTEGER, data TEXT);
             CREATE INDEX IF NOT EXISTS by_chat ON outgoing(chat);
             CREATE TABLE IF NOT EXISTS incoming (sender TEXT PRIMARY KEY, serial INTEGER, at INTEGER, data TEXT);"
        )?;
        db.execute(
            "INSERT INTO identity SELECT ?,0 WHERE NOT EXISTS (SELECT 1 FROM identity)",
            [Uuid::new_v4().to_string()],
        )?;
        let id: String = db.query_row("SELECT id FROM identity", [], |row| row.get(0))?;
        Ok(Self {
            db,
            id: Uuid::parse_str(&id).map_err(|_| Error::PodExchange)?,
        })
    }

    pub(super) fn chat_key(&self, chat: &str) -> String {
        hash(self.id, chat).simple().to_string()
    }

    pub(super) fn version(&self) -> Result<i64> {
        Ok(self
            .db
            .pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    pub(super) fn withdraw(&self, chat: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM outgoing WHERE chat=?",
            [hash(self.id, chat).to_string()],
        )?;
        Ok(())
    }

    pub(super) fn publish(
        &mut self,
        project: Uuid,
        chat: &str,
        events: &[Activity],
        now: i64,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        let key = hash(self.id, chat).to_string();
        tx.execute(
            "DELETE FROM outgoing WHERE chat=? OR at<? OR at>?",
            params![key, now - LIFETIME, now],
        )?;
        for event in events.iter().filter(|e| e.member.chat == chat) {
            if let Some(s) = signal(self.id, project, event) {
                tx.execute(
                    "INSERT INTO outgoing VALUES (?,?,?)",
                    params![key, event.at, serde_json::to_string(&s)?],
                )?;
            }
        }
        tx.execute("DELETE FROM outgoing WHERE rowid IN (SELECT rowid FROM outgoing ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET ?)", [LIMIT as i64])?;
        tx.commit()?;
        Ok(())
    }

    pub fn snapshot(&self, now: i64) -> Result<Snapshot> {
        let serial = self.db.query_row(
            "UPDATE identity SET serial=serial+1 RETURNING serial",
            [],
            |r| r.get(0),
        )?;
        Ok(Snapshot {
            sender: self.id,
            serial,
            signals: self.outgoing(now)?,
        })
    }

    fn outgoing(&self, now: i64) -> Result<Vec<Signal>> {
        let mut stmt = self.db.prepare(
            "SELECT at,data FROM outgoing WHERE at BETWEEN ? AND ? ORDER BY at DESC LIMIT ?",
        )?;
        let mut rows = stmt.query(params![now - LIFETIME, now, LIMIT as i64])?;
        let mut signals = Vec::new();
        while let Some(row) = rows.next()? {
            let mut s: Signal = serde_json::from_str(&row.get::<_, String>(1)?)?;
            s.age = (now - row.get::<_, i64>(0)?) as u16;
            signals.push(s);
        }
        Ok(signals)
    }

    pub fn receive(&mut self, snapshot: &Snapshot, now: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO incoming VALUES (?1,?2,?3,?4)
             ON CONFLICT(sender) DO UPDATE SET serial=?2,at=?3,data=?4 WHERE serial < ?2",
            params![
                snapshot.sender.to_string(),
                snapshot.serial,
                now,
                serde_json::to_string(&snapshot.signals)?
            ],
        )?;
        tx.execute(
            "DELETE FROM incoming WHERE at<? OR at>? OR rowid IN
            (SELECT rowid FROM incoming ORDER BY at DESC LIMIT -1 OFFSET 8)",
            params![now - LEASE, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn append(&self, project: Uuid, events: &mut Vec<Activity>, now: i64) -> Result<()> {
        let branches: HashMap<_, _> = events
            .iter()
            .map(|e| (hash(project, &e.member.branch), e.member.branch.clone()))
            .collect();
        let mut files = HashMap::<_, Vec<_>>::new();
        for e in events.iter().filter(|e| !e.path.is_empty()) {
            let file = file_key(project, &e.path);
            let symbol = e.symbol.as_ref().map(|s| hash(file, s));
            files
                .entry(file)
                .or_default()
                .push((symbol, e.path.clone(), e.symbol.clone()));
        }
        if files.is_empty() {
            return Ok(());
        }
        let mut stmt = self.db.prepare(
            "SELECT at,data FROM incoming WHERE at BETWEEN ? AND ? ORDER BY at DESC LIMIT 8",
        )?;
        let mut rows = stmt.query(params![now - LEASE, now])?;
        let mut seen = std::collections::HashSet::new();
        // Independent clones on this machine use the same fingerprints.
        // Exclude observations already available in this worktree's ledger.
        let here: std::collections::HashSet<_> = events
            .iter()
            .map(|e| hash(self.id, &e.member.chat))
            .collect();
        let mut signals = self.outgoing(now)?;
        signals.retain(|s| !here.contains(&s.chat));
        let mut received = now;
        loop {
            for s in signals {
                let at = received - i64::from(s.age);
                if at < now - LIFETIME || seen.len() >= LIMIT {
                    continue;
                }
                let Some(targets) = files.get(&s.file) else {
                    continue;
                };
                let exact = targets.iter().find(|(id, _, _)| *id == s.symbol);
                let Some((_, path, symbol)) = exact.or_else(|| {
                    targets
                        .iter()
                        .find(|(id, _, _)| id.is_none() || s.symbol.is_none())
                }) else {
                    continue;
                };
                if !seen.insert((
                    s.host,
                    s.chat,
                    s.file,
                    s.symbol,
                    matches!(s.kind, Kind::Commit(_)),
                )) {
                    continue;
                }
                let branch = branches
                    .get(&s.branch)
                    .cloned()
                    .unwrap_or_else(|| format!("branch #{}", &s.branch.simple().to_string()[..6]));
                events.push(Activity {
                    member: Member {
                        chat: s.chat.simple().to_string(),
                        host: Some(s.host.simple().to_string()),
                        agent: match s.agent {
                            Agent::Codex => "Codex",
                            Agent::Claude => "Claude",
                            Agent::Gemini => "Gemini",
                            Agent::Other => "Agent",
                        }
                        .into(),
                        branch,
                        worktree: String::new(),
                    },
                    path: path.clone(),
                    symbol_id: s.symbol,
                    // A wildcard local edit can match an unknown remote declaration.
                    // Keep it distinct from every other named declaration.
                    symbol: s.symbol.map(|id| {
                        symbol
                            .clone()
                            .unwrap_or_else(|| format!("#{}", &id.simple().to_string()[..12]))
                    }),
                    action: match s.kind {
                        Kind::Plan => Action::Plan,
                        Kind::Edit => Action::Edit,
                        Kind::Commit(id) => Action::Commit(format!("{id:08x}")),
                    },
                    at,
                });
            }
            let Some(row) = rows.next()? else { break };
            received = row.get(0)?;
            signals = serde_json::from_str(&row.get::<_, String>(1)?)?;
            signals.retain(|s| s.host != self.id);
        }
        Ok(())
    }
}
