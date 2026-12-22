//! Who used which machine, kept on disk for the app's timeline.
//!
//! The audit log passes each entry on without waiting, and one thread turns
//! them into rows. Nothing here can hold up or fail a lease: if the file
//! cannot be used, the broker works on and `history` says why it is off.
//!
//! Rows hold names, times, and counts. Typed text, commands, their output, and
//! what an agent wrote when asking for a person never reach the file.

mod store;
mod turns;

pub(crate) use turns::RENAMED_FROM;

use crate::{Error, Result};
use sheprd_machine_broker_client::protocol::{AuditEntry, History, MAX_HISTORY_LIMIT};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use store::Store;
use turns::Turns;

/// Entries waiting for the disk before new ones are dropped.
const QUEUE: usize = 4096;
/// How often counts of a turn still going reach the disk. Also how much of one
/// a crash can lose.
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
const PRUNE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

enum Message {
    Entry(AuditEntry),
    Query {
        since_ms: Option<u64>,
        until_ms: Option<u64>,
        limit: usize,
        reply: SyncSender<Result<History>>,
    },
    Stop,
}

/// Where the audit log passes its entries.
#[derive(Clone, Debug)]
pub(crate) struct Sink(SyncSender<Message>);

impl Sink {
    /// Never waits: under a flood, entries are dropped from the history only.
    pub(crate) fn send(&self, entry: &AuditEntry) {
        if let Err(TrySendError::Full(_)) = self.0.try_send(Message::Entry(entry.clone())) {
            tracing::warn!("Machine history is behind; an entry was dropped");
        }
    }
}

/// The history thread. Dropping it writes what is queued and ends open turns.
pub(crate) struct Recorder {
    sender: SyncSender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Starts keeping history at `path`. The file is opened on the thread.
    pub(crate) fn start(path: PathBuf) -> Result<Self> {
        let (sender, receiver) = sync_channel(QUEUE);
        let thread = std::thread::Builder::new()
            .name("machine-history".into())
            .spawn(move || run(&path, &receiver))?;
        Ok(Self {
            sender,
            thread: Some(thread),
        })
    }

    pub(crate) fn sink(&self) -> Sink {
        Sink(self.sender.clone())
    }

    pub(crate) fn query(
        &self,
        since_ms: Option<u64>,
        until_ms: Option<u64>,
        limit: Option<u32>,
    ) -> Result<History> {
        let (reply, answer) = sync_channel(1);
        let limit = limit
            .unwrap_or(MAX_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT);
        let message = Message::Query {
            since_ms,
            until_ms,
            limit: limit as usize,
            reply,
        };
        self.sender
            .try_send(message)
            .map_err(|_| Error::Busy("machine history is busy; retry".into()))?;
        answer
            .recv_timeout(QUERY_TIMEOUT)
            .map_err(|_| Error::Busy("machine history is busy; retry".into()))?
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(path: &Path, receiver: &Receiver<Message>) {
    let mut problem = None;
    let mut turns = match Store::open(path, now_ms()) {
        Ok(store) => Some(Turns::new(store)),
        Err(error) => {
            tracing::warn!(%error, "Machine history is off");
            problem = Some(error.to_string());
            None
        }
    };
    let mut flushed = Instant::now();
    let mut pruned = Instant::now();
    loop {
        let message = receiver.recv_timeout(FLUSH_INTERVAL);
        let mut result = Ok(());
        match message {
            Ok(Message::Entry(entry)) => {
                if let Some(turns) = &mut turns {
                    result = turns.record(&entry);
                }
            }
            Ok(Message::Query {
                since_ms,
                until_ms,
                limit,
                reply,
            }) => {
                let answer = match &mut turns {
                    Some(turns) => turns.query(since_ms, until_ms, limit),
                    None => Ok(History {
                        problem: problem.clone(),
                        ..History::default()
                    }),
                };
                let _ = reply.try_send(answer);
            }
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(turns) = &mut turns
                    && let Err(error) = turns.finish(now_ms())
                {
                    tracing::warn!(%error, "Machine history did not finish cleanly");
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(turns) = &mut turns {
            if flushed.elapsed() >= FLUSH_INTERVAL {
                flushed = Instant::now();
                result = result.and_then(|()| turns.flush());
            }
            if pruned.elapsed() >= PRUNE_INTERVAL {
                pruned = Instant::now();
                result = result.and_then(|()| turns.prune(now_ms()));
            }
        }
        // A full or vanished disk: stop rather than fail on every entry.
        if let Err(error) = result {
            tracing::warn!(%error, "Machine history is off");
            problem = Some(error.to_string());
            turns = None;
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
