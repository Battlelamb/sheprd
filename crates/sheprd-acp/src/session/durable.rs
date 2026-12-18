//! Acceptance and dispatch are separate commits for waiting turns. For an
//! idle chat a single commit does both. No provider call precedes its fence.

mod store;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;

use sheprd_chat_protocol::{CommandId, NoticeLevel, Origin, Queued, Rejection, thread::ThreadId};

use super::{HANDLED, Session, Update};
use store::{Error, FileStore, Saved, Snapshot, TurnStore};

#[derive(Default)]
pub(super) struct Journal {
    store: Option<Box<dyn TurnStore>>,
    active: Option<Saved>,
    accepted: VecDeque<CommandId>,
    blocked: bool,
}

impl Journal {
    fn remember(ids: &mut VecDeque<CommandId>, id: CommandId) {
        ids.retain(|known| *known != id);
        if ids.len() == HANDLED {
            ids.pop_front();
        }
        ids.push_back(id);
    }
}

impl<R: FnMut(Update)> Session<R> {
    pub(super) fn clear_queue(&mut self) {
        if self.interrupt_dispatch() {
            return;
        }
        if self.idle.waking.is_some() {
            self.hold_queue();
            return;
        }
        self.steering.clear();
        self.hook_steer.clear_pending();
        if !self.transcript.queued.is_empty() {
            self.queue_changed(Vec::new());
        }
    }

    pub(super) fn restore_turns(&mut self) {
        let (Some(keep), Some(thread)) = (&self.keep, &self.transcript.thread) else {
            return;
        };
        let store = FileStore {
            dir: keep.dir.clone(),
            thread: thread.id,
        };
        let loaded = store.load();
        self.journal.store = Some(Box::new(store));
        match loaded {
            Ok(Some(state)) => {
                self.journal.accepted = state.accepted;
                for saved in state.active.into_iter().chain(state.waiting) {
                    let mut row = saved.row;
                    if let Some(origin) = saved.origin {
                        self.queued_origins.insert(row.id, origin);
                    }
                    row.held = true;
                    row.steered = false;
                    self.transcript.queued.push(row);
                }
                if !self.transcript.queued.is_empty() {
                    self.review_notice();
                }
            }
            Ok(None) => {}
            Err(error) => self.block_turns(&error),
        }
    }

    pub(super) fn hold_uncertain_steer(&mut self) -> bool {
        if self.journal.store.is_none() {
            return false;
        }
        self.hold_queue();
        self.review_notice();
        true
    }

    fn review_notice(&mut self) {
        self.notice(
            NoticeLevel::Warning,
            "Recovered prompts are held. The agent may already have acted on them. \
             Review the conversation and attached files before choosing Send Now or removing a prompt.".into(),
        );
    }

    fn block_turns(&mut self, error: &Error) {
        if !self.journal.blocked {
            self.journal.blocked = true;
            self.notice(
                NoticeLevel::Error,
                format!(
                    "Cannot safely update saved prompts ({error}). Dispatch paused. \
                         Check thread storage and reopen the thread."
                ),
            );
        }
    }

    pub(super) fn accepted_turn_command(&self, id: CommandId) -> bool {
        self.journal.accepted.contains(&id)
            || self.journal.active.as_ref().is_some_and(|s| s.row.id == id)
            || self.transcript.queued.iter().any(|q| q.id == id)
    }

    fn snapshot(
        &self,
        thread: ThreadId,
        waiting: &[Queued],
        active: Option<Saved>,
        receipt: Option<CommandId>,
    ) -> Snapshot {
        let mut accepted = self.journal.accepted.clone();
        // Refresh a prompt's receipt as it leaves the pinned set.
        for id in self
            .transcript
            .queued
            .iter()
            .map(|q| q.id)
            .chain(self.journal.active.iter().map(|s| s.row.id))
        {
            if !waiting.iter().any(|q| q.id == id) {
                Journal::remember(&mut accepted, id);
            }
        }
        if let Some(id) = receipt {
            Journal::remember(&mut accepted, id);
        }
        Snapshot {
            version: 1,
            thread,
            active,
            waiting: waiting
                .iter()
                .map(|q| Saved {
                    origin: self.queued_origin(q),
                    row: q.clone(),
                })
                .collect(),
            accepted,
        }
    }

    fn commit_turns(
        &mut self,
        waiting: &[Queued],
        active: Option<Saved>,
        receipt: Option<CommandId>,
    ) -> Result<(), Rejection> {
        let Some(store) = &self.journal.store else {
            return Ok(());
        };
        if self.journal.blocked {
            return Err(Rejection::NotReady);
        }
        let Some(thread) = self
            .transcript
            .thread
            .as_ref()
            .filter(|_| self.thread_lock.is_some())
        else {
            self.block_turns(&Error::Invalid);
            return Err(Rejection::NotReady);
        };
        let next = self.snapshot(thread.id, waiting, active, receipt);
        match store.replace(&next) {
            Ok(()) => {
                self.journal.accepted = next.accepted;
                self.journal.active = next.active;
                Ok(())
            }
            Err(Error::Full) => Err(Rejection::QueueFull),
            Err(error) => {
                self.block_turns(&error);
                Err(Rejection::NotReady)
            }
        }
    }

    pub(super) fn save_queue(
        &mut self,
        waiting: &[Queued],
        receipt: Option<CommandId>,
    ) -> Result<(), Rejection> {
        self.commit_turns(waiting, self.journal.active.clone(), receipt)
    }

    pub(super) fn publish_queue(
        &mut self,
        waiting: Vec<Queued>,
        receipt: CommandId,
    ) -> Result<(), Rejection> {
        self.save_queue(&waiting, Some(receipt))?;
        self.queue_changed(waiting);
        Ok(())
    }

    pub(super) fn update_queue(&mut self, waiting: Vec<Queued>) {
        if self.save_queue(&waiting, None).is_ok() {
            self.queue_changed(waiting);
        }
    }

    pub(super) fn begin_dispatch(
        &mut self,
        row: &Queued,
        origin: Option<Origin>,
        remaining: &[Queued],
    ) -> Result<(), Rejection> {
        if self.journal.store.is_none() {
            return Ok(());
        }
        if self.journal.active.is_some() {
            return Err(Rejection::NotReady);
        }
        let active = Saved {
            row: row.clone(),
            origin,
        };
        self.commit_turns(remaining, Some(active), Some(row.id))
    }

    /// Only a matching terminal ACP response retires the dispatch fence.
    pub(super) fn finish_dispatch(&mut self) {
        if self.journal.active.is_some() {
            let _ = self.commit_turns(&self.transcript.queued.clone(), None, None);
        }
    }

    /// A broken transport cannot tell us whether the agent acted.
    fn interrupt_dispatch(&mut self) -> bool {
        if self.journal.store.is_none() {
            return false;
        }
        self.hook_steer.clear_pending();
        self.steering.clear();
        let mut waiting = self.transcript.queued.clone();
        if let Some(active) = &self.journal.active {
            if let Some(origin) = active.origin.clone() {
                self.queued_origins.insert(active.row.id, origin);
            }
            waiting.insert(0, active.row.clone());
        }
        if !waiting.is_empty() {
            for row in &mut waiting {
                row.held = true;
                row.steered = false;
            }
            if self.commit_turns(&waiting, None, None).is_ok() {
                self.queue_changed(waiting);
                self.review_notice();
            }
        }
        true
    }
}

/// Offline mutations must hold thread::Lock across this check and use.
pub(crate) fn pending(dir: &std::path::Path, thread: ThreadId) -> anyhow::Result<bool> {
    let store = FileStore {
        dir: dir.into(),
        thread,
    };
    Ok(store
        .load()?
        .is_some_and(|s| s.active.is_some() || !s.waiting.is_empty()))
}

/// Read a single committed snapshot. Never expose prompt text, edit
/// capabilities, device metadata or file paths in shell output.
pub(crate) fn inspect(thread: ThreadId) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let dir = sheprd_chat_protocol::thread::threads_dir().context("no thread directory")?;
    let store = FileStore { dir, thread };
    let snapshot = store.load()?;
    let rows = snapshot.as_ref().map(summary).unwrap_or_default();
    println!(
        "{}",
        serde_json::json!({"thread":thread, "stored":snapshot.is_some(), "turns":rows})
    );
    Ok(())
}

fn summary(snapshot: &Snapshot) -> Vec<serde_json::Value> {
    snapshot.active.iter().chain(&snapshot.waiting).map(|saved| {
        let row = &saved.row;
        serde_json::json!({
            "id": row.id,
            "attachments": row.attachments.len(),
            "held": row.held,
            "dispatch_uncertain": row.steered || snapshot.active.as_ref().is_some_and(|a| a.row.id == row.id),
        })
    }).collect()
}
