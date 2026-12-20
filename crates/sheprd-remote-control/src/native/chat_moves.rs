//! A reviewed move has one writer. Before the durable decision the source
//! can abort. After it, only activation of the recorded pane may be retried.
mod error;
mod git;
mod peer;
pub(super) use git::workspace;
pub(crate) use peer::{PURPOSE, serve};
#[cfg(test)]
mod tests;

use self::{
    error::{Error, Result},
    git::{Place, Snapshot},
    peer::{Action, Answer},
};
use crate::{
    control::{DeviceId, fleet::MemberId},
    web::{Device, Shared, now_ms},
};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sheprd_chat_protocol::{
    Agent, Command, Entry, EntryId, EntryKind,
    continuation::{self, Fence},
    thread::{self, ThreadId},
};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use uuid::Uuid;

const TTL: u64 = 5 * 60 * 1000;
static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Default)]
pub(crate) struct Jobs {
    grants: Mutex<HashMap<Uuid, Grant>>,
    moves: Mutex<HashMap<ThreadId, Job>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    device: DeviceId,
    source: String,
    until: u64,
    review: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum Request {
    Identity,
    Locate {
        job: Uuid,
    },
    Grant {
        source: String,
    },
    Preview {
        pane: String,
        target: String,
        job: Uuid,
    },
    Start {
        pane: String,
        job: Uuid,
        choice: usize,
        clone: bool,
    },
    Status {
        pane: String,
    },
    Cancel {
        pane: String,
        job: Uuid,
    },
    Recover {
        pane: String,
    },
}

#[derive(Clone, PartialEq)]
struct Review {
    last: EntryId,
    agent: Agent,
    snapshot: Snapshot,
    history: Vec<Entry>,
    total: usize,
    bytes: usize,
    digest: String,
}
#[derive(Clone)]
struct Plan {
    review: Review,
    places: Vec<Place>,
}
struct Job {
    id: Uuid,
    device: DeviceId,
    target: String,
    until: u64,
    phase: Phase,
    plan: Option<Arc<Plan>>,
    cancel: bool,
    error: Option<String>,
}
#[derive(Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Review,
    Checking,
    Copying,
    Verifying,
    Activating,
    Cancelled,
    Failed,
    Done,
}

fn hash(bytes: &[u8]) -> String {
    crate::auth::encode(&Sha256::digest(bytes))
}
fn directory() -> Result<PathBuf> {
    thread::threads_dir().ok_or(Error::Session)
}
fn identity(state: &Shared) -> Result<String> {
    Ok(state.fleet.as_ref().ok_or(Error::Access)?.me().to_string())
}
fn thread_id(state: &Shared, pane: &str) -> Result<ThreadId> {
    if !crate::hub::Hub::is_core_pane(pane) {
        return Err(Error::Session);
    }
    state
        .hub
        .chat(pane)
        .and_then(|chat| chat.thread_id())
        .ok_or(Error::Session)
}
fn eligible(state: &Shared, pane: &str, locked: bool) -> Result<(ThreadId, EntryId, Agent)> {
    let chat = state.hub.chat(pane).ok_or(Error::Session)?;
    let view = chat.continuation_view();
    let t = &view.transcript;
    if !view.connected || !continuation::idle(t) || t.read_only != locked {
        return Err(Error::Busy);
    }
    if state
        .sharing
        .as_ref()
        .is_some_and(|s| s.list().iter().any(|v| v.pane == pane))
    {
        return Err(Error::Session);
    }
    let thread = t.thread.as_ref().ok_or(Error::Session)?;
    let agent = thread.current().ok_or(Error::Session)?.agent;
    if t.harnesses.as_ref().and_then(|h| h.current) != Some(agent) {
        return Err(Error::Session);
    }
    Ok((thread.id, t.last_entry_id().ok_or(Error::Session)?, agent))
}
async fn capture(
    state: &Shared,
    pane: &str,
    id: ThreadId,
    locked: bool,
) -> Result<(Review, Vec<u8>)> {
    let (current, last, agent) = eligible(state, pane, locked)?;
    if current != id {
        return Err(Error::Changed);
    }
    tokio::task::spawn_blocking(move || {
        let dir = directory()?;
        let record = thread::Record::read(&thread::record_path(&dir, &id))?;
        if record.thread.id != id || record.thread.current().map(|s| s.agent) != Some(agent) {
            return Err(Error::Changed);
        }
        let entries = thread::file::Contents::read(&thread::transcript_path(&dir, &id))?;
        let (total, history) = continuation::excerpt(&entries.entries);
        if history.is_empty() {
            return Err(Error::Session);
        }
        let text = serde_json::to_vec(&history)?;
        git::scan(&text)?;
        let (snapshot, pack) = git::capture(&record.cwd)?;
        let bytes = text.len() + pack.len();
        if bytes > git::LIMIT {
            return Err(Error::Limit);
        }
        let digest = hash(&pack);
        Ok((
            Review {
                last,
                agent,
                snapshot,
                history,
                total,
                bytes,
                digest,
            },
            pack,
        ))
    })
    .await?
}
async fn reconcile(state: &Shared, pane: &str, thread: ThreadId, locked: bool) -> Result<()> {
    match state
        .hub
        .command(pane, Command::SyncHandoff { thread, locked })
        .await
    {
        Ok(None) => Ok(()),
        _ => Err(Error::Session),
    }
}

impl Job {
    fn view(&self) -> Value {
        let mut v = json!({"phase":self.phase,"job":self.id,"target":self.target});
        if self.cancel && self.running() {
            v["phase"] = json!("cancelling")
        }
        if let Some(e) = &self.error {
            v["error"] = json!(e)
        }
        if let Some(plan) = &self.plan {
            let r = &plan.review;
            let messages: Vec<_> = r
                .history
                .iter()
                .filter_map(|e| match &e.kind {
                    EntryKind::User { text, .. } => Some(format!("You · {text}")),
                    EntryKind::Agent { text } => Some(format!("{} · {text}", r.agent)),
                    _ => None,
                })
                .collect();
            v["review"] = json!({"snapshot":r.snapshot,"places":plan.places,"bytes":r.bytes,"messages":messages,"total":r.total,"agent":r.agent});
        }
        v
    }
}

pub(crate) async fn request(
    State(state): State<Shared>,
    Device(device): Device,
    Json(req): Json<Request>,
) -> Json<Value> {
    Json(
        handle(&state, device, req)
            .await
            .unwrap_or_else(|e| json!({"phase":"failed","error":e.to_string()})),
    )
}

async fn handle(state: &Shared, device: DeviceId, req: Request) -> Result<Value> {
    if state.demo || !cfg!(unix) {
        return Err(Error::Session);
    }
    let member = identity(state)?;
    let jobs = &state.chat_moves;
    let now = now_ms();
    match req {
        Request::Identity => Ok(json!({"phase":"available","member":member})),
        Request::Locate { job } => {
            let pane = peer::locate(state, job)?;
            Ok(json!({"phase":"done","member":member,"destination":pane}))
        }
        Request::Grant { source } => {
            let peer = MemberId::from_hex(&source).ok_or(Error::Access)?;
            if !state.hub.can_receive_chat()
                || !crate::fleet::grants::still_allowed(
                    state.fleet.as_ref().ok_or(Error::Access)?,
                    &peer,
                )
            {
                return Err(Error::Access);
            }
            let job = Uuid::new_v4();
            let mut grants = jobs.grants.lock().await;
            grants.retain(|_, v| v.until > now);
            if grants.len() >= 64 {
                return Err(Error::Busy);
            }
            grants.insert(
                job,
                Grant {
                    source,
                    review: None,
                    device,
                    until: now + TTL,
                },
            );
            Ok(json!({"phase":"available","member":member,"job":job}))
        }
        Request::Preview { pane, target, job } => {
            let _permit = WORKERS.try_acquire().map_err(|_| Error::Busy)?;
            let id = thread_id(state, &pane)?;
            if continuation::read(&directory()?, id)?.is_some() {
                return Err(Error::Busy);
            }
            eligible(state, &pane, false)?;
            reconcile(state, &pane, id, false).await?;
            let (review, _) = capture(state, &pane, id, false).await?;
            let metadata = review.snapshot.metadata();
            let Answer::Choices(places) = peer::call(
                state,
                &target,
                job,
                Action::Inspect {
                    agent: review.agent,
                    snapshot: metadata,
                },
                None,
            )
            .await?
            else {
                return Err(Error::Changed);
            };
            if places.is_empty() || places.len() > 128 {
                return Err(Error::Limit);
            }
            let mut moves = jobs.moves.lock().await;
            moves.retain(|_, j| j.until > now || j.running());
            if moves.len() >= 32
                || moves.get(&id).is_some_and(|j| j.running())
                || continuation::read(&directory()?, id)?.is_some()
            {
                return Err(Error::Busy);
            }
            let entry = Job {
                id: job,
                device,
                target,
                until: now + TTL,
                phase: Phase::Review,
                plan: Some(Arc::new(Plan { review, places })),
                cancel: false,
                error: None,
            };
            let result = entry.view();
            moves.insert(id, entry);
            Ok(result)
        }
        Request::Start {
            pane,
            job,
            choice,
            clone,
        } => {
            let id = thread_id(state, &pane)?;
            let mut moves = jobs.moves.lock().await;
            let j = moves
                .get_mut(&id)
                .filter(|j| j.id == job && j.device == device)
                .ok_or(Error::Changed)?;
            if j.phase != Phase::Review {
                return Ok(j.view());
            }
            let plan = j.plan.clone().ok_or(Error::Changed)?;
            let place = plan
                .places
                .get(choice)
                .filter(|p| p.clone == clone)
                .cloned()
                .ok_or(Error::Changed)?;
            if now > j.until || continuation::read(&directory()?, id)?.is_some() {
                return Err(Error::Changed);
            }
            let permit = WORKERS.try_acquire().map_err(|_| Error::Busy)?;
            let target = j.target.clone();
            j.phase = Phase::Checking;
            j.plan = None;
            let state = state.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let project = place.repository.clone();
                let outcome = transfer(&state, &pane, id, job, &target, &plan.review, place).await;
                let mut moves = state.chat_moves.moves.lock().await;
                if let Some(j) = moves.get_mut(&id) {
                    j.phase = match outcome {
                        Ok(()) => Phase::Done,
                        Err(Error::Cancelled) => Phase::Cancelled,
                        Err(e) => {
                            j.error = Some(if j.phase == Phase::Verifying {
                                format!(
                                    "{e} The destination may have retained a locked chat or files. Check {} and ~/.herdr/worktrees/move-{job} before retrying.",
                                    project.display()
                                )
                            } else {
                                e.to_string()
                            });
                            Phase::Failed
                        }
                    };
                }
            });
            Ok(j.view())
        }
        Request::Cancel { pane, job } => {
            let id = thread_id(state, &pane)?;
            let mut moves = jobs.moves.lock().await;
            let j = moves
                .get_mut(&id)
                .filter(|j| j.device == device && j.id == job)
                .ok_or(Error::Changed)?;
            if matches!(j.phase, Phase::Checking | Phase::Copying) {
                j.cancel = true
            }
            Ok(j.view())
        }
        Request::Status { ref pane } | Request::Recover { ref pane } => {
            let id = thread_id(state, pane)?;
            let dir = directory()?;
            let moves = jobs.moves.lock().await;
            if let Some(j) = moves.get(&id).filter(|j| j.running()) {
                if j.device != device {
                    return Ok(json!({"phase":"receiving"}));
                }
                return Ok(j.view());
            }
            match continuation::read(&dir, id)? {
                Some(Fence::Moved {
                    job,
                    target,
                    pane: remote,
                    confirmed,
                }) => {
                    drop(moves);
                    if !confirmed {
                        if !matches!(req, Request::Recover { .. }) {
                            return Ok(json!({"phase":"uncertain","target":target}));
                        }
                        if let Err(e) = activate(state, id, &target, job, &remote).await {
                            return Ok(
                                json!({"phase":"uncertain","target":target,"error":e.to_string()}),
                            );
                        }
                    }
                    Ok(json!({"phase":"done","job":job,"target":target,"destination":remote}))
                }
                Some(Fence::Arrived { .. }) => Err(Error::FirstMessage),
                Some(Fence::Receiving { .. }) => Ok(json!({"phase":"receiving"})),
                Some(Fence::Preparing { job, .. }) => {
                    if !matches!(req, Request::Recover { .. }) {
                        return Ok(
                            json!({"phase":"interrupted","error":format!("The destination may retain files under ~/.herdr/worktrees/move-{job}. Check before retrying.")}),
                        );
                    }
                    continuation::store(&dir, id, None)?;
                    drop(moves);
                    reconcile(state, pane, id, false).await?;
                    Ok(json!({"phase":"cancelled"}))
                }
                None => {
                    // A connection can drop between clearing the abort marker
                    // and the ACP acknowledgement. Re-read it on the writer.
                    if state
                        .hub
                        .chat(pane)
                        .is_some_and(|c| c.read(|t| t.read_only))
                    {
                        drop(moves);
                        if matches!(req, Request::Recover { .. }) {
                            reconcile(state, pane, id, false).await?;
                            return Ok(json!({"phase":"cancelled"}));
                        }
                        return Ok(json!({"phase":"interrupted"}));
                    }
                    if let Some(entry) = moves
                        .get(&id)
                        .filter(|j| j.device == device && j.until > now && j.phase != Phase::Done)
                    {
                        return Ok(entry.view());
                    }
                    Ok(json!({"phase":"available","member":member}))
                }
            }
        }
    }
}

impl Job {
    fn running(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking | Phase::Copying | Phase::Verifying | Phase::Activating
        )
    }
    #[cfg(test)]
    fn completed(id: Uuid, device: DeviceId, target: String) -> Self {
        Self {
            id,
            device,
            target,
            until: now_ms() + TTL,
            phase: Phase::Done,
            plan: None,
            cancel: false,
            error: None,
        }
    }
}

async fn step(state: &Shared, id: ThreadId, phase: Phase) -> Result<()> {
    let mut moves = state.chat_moves.moves.lock().await;
    let j = moves.get_mut(&id).ok_or(Error::Changed)?;
    if j.cancel {
        return Err(Error::Cancelled);
    }
    if state.auth().devices().get(&j.device).is_none() {
        return Err(Error::Access);
    }
    j.phase = phase;
    Ok(())
}
async fn activate(state: &Shared, id: ThreadId, target: &str, job: Uuid, pane: &str) -> Result<()> {
    match peer::call(
        state,
        target,
        job,
        Action::Activate {
            pane: pane.to_owned(),
        },
        None,
    )
    .await?
    {
        Answer::Done => {
            continuation::store(
                &directory()?,
                id,
                Some(&Fence::Moved {
                    job,
                    target: target.to_owned(),
                    pane: pane.to_owned(),
                    confirmed: true,
                }),
            )?;
            Ok(())
        }
        _ => Err(Error::Changed),
    }
}
async fn transfer(
    state: &Shared,
    pane: &str,
    id: ThreadId,
    job: Uuid,
    target: &str,
    r: &Review,
    place: Place,
) -> Result<()> {
    let dir = directory()?;
    step(state, id, Phase::Checking).await?;
    if continuation::read(&dir, id)?.is_some() {
        return Err(Error::Busy);
    }
    continuation::store(&dir, id, Some(&Fence::Preparing { job, last: r.last }))?;
    let attempt = async {
        reconcile(state, pane, id, true).await?;
        let (fresh, pack) = capture(state, pane, id, true).await?;
        if fresh != *r {
            return Err(Error::Changed);
        }
        step(state, id, Phase::Copying).await?;
        let action = Action::Prepare {
            source: id,
            agent: r.agent,
            snapshot: r.snapshot.metadata(),
            place,
            digest: r.digest.clone(),
        };
        let Answer::Ready(remote) =
            peer::call(state, target, job, action, Some((&pack, &r.history))).await?
        else {
            return Err(Error::Changed);
        };
        drop(pack);
        if capture(state, pane, id, true).await?.0 != *r {
            return Err(Error::Changed);
        }
        step(state, id, Phase::Activating).await?;
        Ok(remote)
    }
    .await;
    match attempt {
        Ok(remote) => {
            // Never roll back after this durable decision, even if the reply
            // is lost. Recovery replays activation of this exact pane only.
            continuation::store(
                &dir,
                id,
                Some(&Fence::Moved {
                    job,
                    target: target.to_owned(),
                    pane: remote.clone(),
                    confirmed: false,
                }),
            )?;
            activate(state, id, target, job, &remote).await
        }
        Err(error) => {
            continuation::store(&dir, id, None)?;
            reconcile(state, pane, id, false).await?;
            Err(error)
        }
    }
}
