//! A distinct fleet tunnel purpose. Proof of membership alone does not
//! authorize a move. Check computer access and the target phone's grant.
use super::{
    error::{Error, Result},
    git::{self, Place, Snapshot},
    *,
};
use crate::{
    control::fleet::{MemberId, removal::prove},
    desktop::{connect, keys::Keys},
    fleet::{grants, removals},
};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(crate) const PURPOSE: u8 = 5;
const FRAME: usize = 1024 * 1024;
static INBOUND: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Serialize, Deserialize)]
pub(super) enum Action {
    Inspect {
        agent: Agent,
        snapshot: Snapshot,
    },
    Prepare {
        source: ThreadId,
        agent: Agent,
        snapshot: Snapshot,
        place: Place,
        digest: String,
    },
    Activate {
        pane: String,
    },
}
#[derive(Serialize, Deserialize)]
struct Envelope {
    job: Uuid,
    action: Action,
}
#[derive(Serialize, Deserialize)]
pub(super) enum Answer {
    Choices(Vec<Place>),
    Ready(String),
    Done,
    Failure(String),
}

async fn send(io: &mut (impl AsyncWrite + Unpin), data: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(data)?;
    if bytes.len() > FRAME {
        return Err(Error::Limit);
    }
    io.write_u32(bytes.len() as u32).await?;
    io.write_all(&bytes).await?;
    io.flush().await?;
    Ok(())
}

async fn receive<T: DeserializeOwned>(io: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let n = io.read_u32().await? as usize;
    if n > FRAME {
        return Err(Error::Limit);
    }
    let mut bytes = vec![0; n];
    io.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn route(state: &Shared, target: &str) -> Result<crate::desktop::record::Record> {
    let fleet = state.fleet.as_ref().ok_or(Error::Access)?;
    let peer = MemberId::from_hex(target).ok_or(Error::Access)?;
    let suspended = fleet.suspended();
    if peer == fleet.me() || suspended.contains(&peer) || suspended.contains(&fleet.me()) {
        return Err(Error::Access);
    }
    let inner = fleet.inner();
    let log = inner.log.as_ref().ok_or(Error::Access)?.state();
    let member = log.members.get(&peer).ok_or(Error::Access)?;
    let host = member
        .bundle
        .host
        .as_ref()
        .ok_or(Error::Access)?
        .id()
        .map_err(|_| Error::Access)?;
    if !log.allowed(&host, &fleet.me()) {
        return Err(Error::Access);
    }
    removals::record(log, &host, &member.bundle.name).ok_or(Error::Access)
}

pub(super) async fn call(
    state: &Shared,
    target: &str,
    job: Uuid,
    action: Action,
    upload: Option<(&[u8], &[Entry])>,
) -> Result<Answer> {
    let record = route(state, target)?;
    let fleet = state.fleet.as_ref().ok_or(Error::Access)?;
    let dir = fleet.state_dir().to_owned();
    let keys = tokio::task::spawn_blocking(move || Keys::load_or_create(&dir))
        .await?
        .map_err(|_| Error::Access)?;
    let result = tokio::time::timeout(Duration::from_secs(300), async {
        let (_connection, mut tunnel) = connect::open_record(&record, &keys)
            .await
            .map_err(|_| Error::Offline)?;
        let proof = prove(fleet.key(), &tunnel.hash);
        let io = &mut tunnel.io;
        io.write_u8(PURPOSE).await?;
        io.write_all(&proof).await?;
        let source = match &action {
            Action::Prepare { source, .. } => Some(*source),
            _ => None,
        };
        send(io, &Envelope { job, action }).await?;
        if let Some((pack, history)) = upload {
            // Receiver validates the grant before accepting payload bytes.
            match receive::<Answer>(io).await? {
                Answer::Done => {}
                Answer::Failure(reason) => return Err(Error::Refused(reason)),
                _ => return Err(Error::Access),
            }
            route(state, target)?;
            let id = source.ok_or(Error::Changed)?;
            step(state, id, Phase::Copying).await?;
            send(io, &history).await?;
            io.write_u32(pack.len() as u32).await?;
            for chunk in pack.chunks(256 * 1024) {
                step(state, id, Phase::Copying).await?;
                io.write_all(chunk).await?;
            }
            // Cancellation and entering verification linearize under the
            // same job lock. A dropped upload cannot create a checkout.
            route(state, target)?;
            step(state, id, Phase::Verifying).await?;
            io.write_u8(1).await?;
            io.flush().await?;
        }
        receive::<Answer>(io).await
    })
    .await
    .map_err(|_| Error::Offline)??;
    match result {
        Answer::Failure(reason) => Err(Error::Refused(reason)),
        reply => Ok(reply),
    }
}

pub(crate) async fn serve(
    state: &Shared,
    member: MemberId,
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
) {
    let Ok(_permit) = INBOUND.try_acquire() else {
        return;
    };
    let _ = tokio::time::timeout(Duration::from_secs(310), async {
        let answer = handle(state, member, io)
            .await
            .unwrap_or_else(|e| Answer::Failure(e.to_string()));
        send(io, &answer).await
    })
    .await;
}

fn authorize(state: &Shared, member: MemberId, grant: &Grant) -> Result<()> {
    let fleet = state.fleet.as_ref().ok_or(Error::Access)?;
    if fleet.suspended().contains(&fleet.me())
        || grant.source != member.to_string()
        || !grants::still_allowed(fleet, &member)
        || state.auth().devices().get(&grant.device).is_none()
    {
        return Err(Error::Access);
    }
    Ok(())
}

fn receipt(state: &Shared, id: Uuid) -> PathBuf {
    state
        .auth()
        .state_dir()
        .join("continuations")
        .join(id.to_string())
}
#[derive(Serialize, Deserialize)]
struct Receipt {
    grant: Grant,
    thread: ThreadId,
    pane: String,
}

fn load_receipt(state: &Shared, job: Uuid) -> Result<Receipt> {
    let data = crate::desktop::files::read_bounded(&receipt(state, job), 4096)
        .map_err(|_| Error::Session)?
        .ok_or(Error::Changed)?;
    Ok(serde_json::from_slice(&data)?)
}

fn current_pane(state: &Shared, thread: ThreadId) -> Result<String> {
    state
        .hub
        .layout()
        .chats()
        .find(|chat| thread_id(state, &chat.pane).ok() == Some(thread))
        .map(|chat| chat.pane.clone())
        .ok_or(Error::Offline)
}

/// A pane id can be reused after a restart. Only route to a live chat
/// whose saved thread still matches the receipt.
pub(super) fn locate(state: &Shared, job: Uuid) -> Result<String> {
    let saved = load_receipt(state, job)?;
    current_pane(state, saved.thread)
}

/// Receipt and live thread were verified by the caller. An acknowledgement
/// may be lost before or after the first local prompt consumes the excerpt.
fn mark_arrived(dir: &std::path::Path, thread: ThreadId, job: Uuid) -> Result<()> {
    match continuation::read(dir, thread)? {
        Some(Fence::Receiving { job: id, history }) if job == id => {
            continuation::store(dir, thread, Some(&Fence::Arrived { job, history }))?
        }
        Some(Fence::Arrived { job: id, .. }) if job == id => {}
        None => {}
        _ => return Err(Error::Changed),
    }
    Ok(())
}

async fn handle(
    state: &Shared,
    member: MemberId,
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> Result<Answer> {
    let Envelope { job, action } = receive(io).await?;
    let path = receipt(state, job);
    if let Action::Activate { pane } = action {
        let saved = load_receipt(state, job)?;
        authorize(state, member, &saved.grant)?;
        if saved.pane != pane {
            return Err(Error::Changed);
        }
        let dir = directory()?;
        let thread = saved.thread;
        let pane = current_pane(state, thread)?;
        // Two recovery taps must not both observe Receiving and rewrite
        // the excerpt after the first prompt has consumed it.
        {
            let _guard = state.chat_moves.moves.lock().await;
            mark_arrived(&dir, thread, job)?;
        }
        reconcile(state, &pane, thread, false).await?;
        return Ok(Answer::Done);
    }
    let grant = state
        .chat_moves
        .grants
        .lock()
        .await
        .get(&job)
        .cloned()
        .filter(|g| g.until > now_ms())
        .ok_or(Error::Access)?;
    authorize(state, member, &grant)?;
    let (agent, snapshot) = match &action {
        Action::Inspect { agent, snapshot }
        | Action::Prepare {
            agent, snapshot, ..
        } => (*agent, snapshot.clone()),
        _ => return Err(Error::Changed),
    };
    if !state.hub.can_receive_chat()
        || !super::super::installed_agents(state.hub.program().as_deref())
            .await
            .is_some_and(|agents| agents.contains(&agent))
    {
        return Err(Error::Agent);
    }
    let metadata = serde_json::to_vec(&(agent, &snapshot))?;
    let layout = state.hub.layout();
    let choices = tokio::task::spawn_blocking(move || {
        git::places(&snapshot, crate::web::folders(&layout), job)
    })
    .await??;
    let fingerprint = hash(&serde_json::to_vec(&(metadata, &choices))?);
    let Action::Prepare {
        snapshot,
        place,
        digest,
        ..
    } = action
    else {
        let mut grants = state.chat_moves.grants.lock().await;
        let ticket = grants.get_mut(&job).ok_or(Error::Access)?;
        if ticket.review.is_some() {
            return Err(Error::Changed);
        }
        ticket.review = Some(fingerprint);
        return Ok(Answer::Choices(choices));
    };
    if grant.review.as_ref() != Some(&fingerprint)
        || !choices.contains(&place)
        || path.try_exists()?
        || state.chat_moves.grants.lock().await.remove(&job).is_none()
    {
        return Err(Error::Changed);
    }
    send(io, &Answer::Done).await?;
    let history: Vec<Entry> = receive(io).await?;
    let text = serde_json::to_vec(&history)?;
    git::scan(&text)?;
    let size = io.read_u32().await? as usize;
    if size > git::LIMIT.saturating_sub(text.len()) {
        return Err(Error::Limit);
    }
    let mut pack = vec![0; size];
    io.read_exact(&mut pack).await?;
    if io.read_u8().await? != 1 {
        return Err(Error::Cancelled);
    }
    if hash(&pack) != digest || continuation::excerpt(&history).1 != history || history.is_empty() {
        return Err(Error::Changed);
    }
    authorize(state, member, &grant)?;
    let root = sheprd_client::herdr::worktree::root().ok_or(Error::Repository)?;
    let cwd =
        tokio::task::spawn_blocking(move || git::restore(&snapshot, &place, &pack, &root, job))
            .await??;
    authorize(state, member, &grant)?;
    let thread = ThreadId::random();
    let dir = directory()?;
    continuation::store(&dir, thread, Some(&Fence::Receiving { job, history }))?;
    let pane = state
        .hub
        .receive_chat(cwd.to_string_lossy().into_owned(), agent, thread)
        .await
        .map_err(|_| Error::Agent)?;
    if !state.hub.chat_ready(&pane, Duration::from_secs(45)).await {
        return Err(Error::Agent);
    }
    let chat = state.hub.chat(&pane).ok_or(Error::Agent)?;
    let view = chat.continuation_view();
    let t = &view.transcript;
    if !view.connected
        || !continuation::idle(t)
        || !t.read_only
        || t.auto_accept
        || t.thread.as_ref().is_none_or(|v| v.id != thread)
    {
        return Err(Error::Agent);
    }
    authorize(state, member, &grant)?;
    let data = serde_json::to_vec(&Receipt {
        grant,
        thread,
        pane: pane.clone(),
    })?;
    crate::desktop::files::write_private(&path, &data).map_err(|_| Error::Session)?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().ok_or(Error::Session)?)?.sync_all()?;
    Ok(Answer::Ready(pane))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_after_a_lost_reply_never_replaces_a_newer_move() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        let thread = ThreadId::random();
        let job = Uuid::new_v4();
        let other = Uuid::new_v4();
        continuation::store(
            dir,
            thread,
            Some(&Fence::Receiving {
                job,
                history: Vec::new(),
            }),
        )?;
        assert!(mark_arrived(dir, thread, other).is_err());
        mark_arrived(dir, thread, job)?;
        mark_arrived(dir, thread, job)?;
        assert!(
            matches!(continuation::read(dir,thread)?,Some(Fence::Arrived{job:id,..}) if id==job)
        );
        continuation::store(dir, thread, None)?;
        mark_arrived(dir, thread, job)?;
        assert!(continuation::read(dir, thread)?.is_none());
        continuation::store(
            dir,
            thread,
            Some(&Fence::Preparing {
                job: other,
                last: EntryId(1),
            }),
        )?;
        assert!(mark_arrived(dir, thread, job).is_err());
        assert!(
            matches!(continuation::read(dir,thread)?,Some(Fence::Preparing{job:id,..}) if id==other)
        );
        Ok(())
    }

    #[tokio::test]
    async fn oversized_envelopes_fail_before_reading_the_body() -> anyhow::Result<()> {
        let (mut sender, mut reader) = tokio::io::duplex(1024);
        sender.write_u32((FRAME + 1) as u32).await?;
        drop(sender);
        assert!(matches!(
            receive::<Envelope>(&mut reader).await,
            Err(Error::Limit)
        ));
        Ok(())
    }
}
