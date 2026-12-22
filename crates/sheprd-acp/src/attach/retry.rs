//! Background retry for binding the attach socket when startup hits disk full
//! (`ENOSPC` / `EDQUOT`). Once space is freed and the bind succeeds, the caller
//! is notified with the bound endpoint so the pane reporter can publish it.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::Duration,
};

use crossbeam_channel::Sender;
use sheprd_chat_protocol::{EndpointId, NoticeLevel};

use super::Server;
use crate::{Error, Result, session::Input};

/// Backoff between bind retries after a disk-full error; the last entry repeats.
const RETRY_DELAYS: &[Duration] = &[
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// Whether `error` is a transient out-of-space bind failure worth retrying.
pub(crate) fn is_storage_full(error: &Error) -> bool {
    let Error::Bind { source, .. } = error else {
        return false;
    };
    let quota_exceeded = {
        #[cfg(unix)]
        {
            source.raw_os_error() == Some(rustix::io::Errno::DQUOT.raw_os_error())
        }
        #[cfg(not(unix))]
        {
            false
        }
    };
    source.kind() == io::ErrorKind::StorageFull || quota_exceeded
}

/// Result of the initial attach bind attempt at startup.
pub(crate) enum Prepared {
    Bound {
        server: Server,
        endpoint: EndpointId,
    },
    Pending(PendingBind),
    None,
}

pub(crate) struct PendingBind {
    path: PathBuf,
    endpoint: EndpointId,
    inputs: Sender<Input>,
}

/// Owns either an already-bound [`Server`] or a background retry loop that will
/// store the [`Server`] when space frees up and release it on drop.
pub(crate) enum ListenerHandle {
    Bound { _server: Server },
    Retrying { _handle: RetryingHandle },
    None,
}

pub(crate) struct RetryingHandle {
    state: Arc<(Mutex<RetryState>, Condvar)>,
    handle: Option<thread::JoinHandle<()>>,
}

struct RetryState {
    stop: bool,
    server: Option<Server>,
}

impl Drop for RetryingHandle {
    fn drop(&mut self) {
        let (lock, wake) = &*self.state;
        lock.lock().unwrap_or_else(PoisonError::into_inner).stop = true;
        wake.notify_one();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        // Release any bound socket once the retry thread has exited.
        let server = lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .server
            .take();
        drop(server);
    }
}

/// Attempts the initial bind once; on disk-full, returns [`Prepared::Pending`]
/// so the caller can start retrying once its pane reporter is ready.
pub(crate) fn prepare(
    address: Option<Result<(PathBuf, EndpointId)>>,
    inputs: Sender<Input>,
    notices: &mut Vec<(NoticeLevel, String)>,
) -> Prepared {
    let Some(address) = address else {
        return Prepared::None;
    };
    let (path, endpoint) = match address {
        Ok(pair) => pair,
        Err(error) => {
            notices.push((
                NoticeLevel::Warning,
                format!("Sheprd cannot attach: {:#}", anyhow::Error::from(error)),
            ));
            return Prepared::None;
        }
    };
    match Server::listen(&path, inputs.clone()) {
        Ok(server) => Prepared::Bound { server, endpoint },
        Err(error) if is_storage_full(&error) => {
            notices.push((
                NoticeLevel::Warning,
                format!(
                    "Sheprd cannot attach (retrying when disk space is free): {:#}",
                    anyhow::Error::from(error)
                ),
            ));
            Prepared::Pending(PendingBind {
                path,
                endpoint,
                inputs,
            })
        }
        Err(error) => {
            notices.push((
                NoticeLevel::Warning,
                format!("Sheprd cannot attach: {:#}", anyhow::Error::from(error)),
            ));
            Prepared::None
        }
    }
}

impl Prepared {
    /// The endpoint that is already listening, if the initial bind succeeded.
    pub(crate) fn endpoint(&self) -> Option<&EndpointId> {
        match self {
            Self::Bound { endpoint, .. } => Some(endpoint),
            Self::Pending(_) | Self::None => None,
        }
    }

    /// The endpoint reserved for this chat, including while a disk-full bind
    /// retry is pending, so continuity records and history stay wired to it.
    pub(crate) fn reserved_endpoint(&self) -> Option<&EndpointId> {
        match self {
            Self::Bound { endpoint, .. } => Some(endpoint),
            Self::Pending(pending) => Some(&pending.endpoint),
            Self::None => None,
        }
    }

    pub(crate) fn is_pending(&self) -> bool {
        matches!(self, Self::Pending(_))
    }

    /// Consumes the prepared state, spawning the background retry loop only if
    /// the initial bind hit a transient disk-full error.
    pub(crate) fn start(
        self,
        on_bound: impl FnOnce(EndpointId) + Send + 'static,
    ) -> Result<ListenerHandle> {
        match self {
            Self::Bound { server, .. } => Ok(ListenerHandle::Bound { _server: server }),
            Self::Pending(pending) => pending
                .start_with(Server::listen, RETRY_DELAYS, on_bound)
                .map(|handle| ListenerHandle::Retrying { _handle: handle }),
            Self::None => Ok(ListenerHandle::None),
        }
    }
}

impl PendingBind {
    fn start_with<F>(
        self,
        mut bind: F,
        delays: &'static [Duration],
        on_bound: impl FnOnce(EndpointId) + Send + 'static,
    ) -> Result<RetryingHandle>
    where
        F: FnMut(&Path, Sender<Input>) -> Result<Server> + Send + 'static,
    {
        let state = Arc::new((
            Mutex::new(RetryState {
                stop: false,
                server: None,
            }),
            Condvar::new(),
        ));
        let shared = Arc::clone(&state);
        let handle = thread::Builder::new()
            .name("chat-bind-retry".to_owned())
            .spawn(move || {
                let (lock, wake) = &*shared;
                let mut attempt = 0usize;
                loop {
                    let delay = delays
                        .get(attempt)
                        .or_else(|| delays.last())
                        .copied()
                        .unwrap_or(Duration::from_secs(30));
                    attempt = attempt.saturating_add(1);
                    {
                        let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        if guard.stop {
                            return;
                        }
                        let (guard, _) = wake
                            .wait_timeout(guard, delay)
                            .unwrap_or_else(PoisonError::into_inner);
                        if guard.stop {
                            return;
                        }
                    }
                    match bind(&self.path, self.inputs.clone()) {
                        Ok(server) => {
                            let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                            if guard.stop {
                                drop(guard);
                                drop(server);
                                return;
                            }
                            guard.server = Some(server);
                            drop(guard);
                            on_bound(self.endpoint);
                            return;
                        }
                        Err(error) if is_storage_full(&error) => {}
                        Err(_) => return,
                    }
                }
            })?;
        Ok(RetryingHandle {
            state,
            handle: Some(handle),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Instant,
    };

    const FAST: &[Duration] = &[Duration::from_millis(10)];
    /// How long the retry thread may take: a busy CI machine can stall the
    /// whole test run for several seconds.
    const WAIT: Duration = Duration::from_secs(60);
    const SLOW: &[Duration] = &[Duration::from_secs(30)];

    fn test_address() -> (EndpointId, PathBuf, Option<tempfile::TempDir>) {
        let id = EndpointId::random();
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let address = sheprd_chat_protocol::endpoint_path(&dir.path().join("acp"), &id);
            (id, address, Some(dir))
        }
        #[cfg(windows)]
        {
            let address = sheprd_chat_protocol::endpoint_address(&id).unwrap();
            (id, address, None)
        }
    }

    fn storage_full(path: &Path) -> Error {
        Error::Bind {
            path: path.to_owned(),
            source: io::Error::from(io::ErrorKind::StorageFull),
        }
    }

    #[test]
    fn prepared_pending_exposes_reserved_endpoint_only() {
        let (endpoint, socket, _dir) = test_address();
        let (inputs, _rx) = crossbeam_channel::bounded(4);
        let prepared = Prepared::Pending(PendingBind {
            path: socket,
            endpoint: endpoint.clone(),
            inputs,
        });
        assert!(prepared.endpoint().is_none());
        assert_eq!(prepared.reserved_endpoint(), Some(&endpoint));
        assert!(prepared.is_pending());
        assert!(Prepared::None.reserved_endpoint().is_none());
    }

    #[test]
    fn recognizes_storage_full_and_ignores_other_errors() {
        let path = PathBuf::from("/tmp/x.sock");
        assert!(is_storage_full(&storage_full(&path)));
        assert!(!is_storage_full(&Error::NoEndpointDir));
        assert!(!is_storage_full(&Error::Bind {
            path,
            source: io::Error::from(io::ErrorKind::AddrInUse),
        }));
    }

    #[test]
    fn retries_after_storage_full_and_notifies_once_bound() {
        let (endpoint, socket, _dir) = test_address();
        let (inputs, _rx) = crossbeam_channel::bounded(4);
        let pending = PendingBind {
            path: socket.clone(),
            endpoint: endpoint.clone(),
            inputs,
        };
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen_attempts = Arc::clone(&attempts);
        let (bound_tx, bound_rx) = crossbeam_channel::bounded(1);
        let handle = pending
            .start_with(
                move |path, inputs| {
                    if seen_attempts.fetch_add(1, Ordering::Relaxed) < 2 {
                        return Err(storage_full(path));
                    }
                    Server::listen(path, inputs)
                },
                FAST,
                move |id| {
                    let _ = bound_tx.send(id);
                },
            )
            .unwrap();
        assert_eq!(bound_rx.recv_timeout(WAIT).unwrap(), endpoint);
        assert_eq!(attempts.load(Ordering::Relaxed), 3);
        #[cfg(unix)]
        assert!(socket.exists());
        drop(handle);
        #[cfg(unix)]
        assert!(!socket.exists());
    }

    #[test]
    fn stops_retrying_on_non_transient_bind_error() {
        let (endpoint, socket, _dir) = test_address();
        let (inputs, _rx) = crossbeam_channel::bounded(4);
        let pending = PendingBind {
            path: socket,
            endpoint,
            inputs,
        };
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&attempts);
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        let handle = pending
            .start_with(
                move |path, _| {
                    let n = seen.fetch_add(1, Ordering::Relaxed);
                    if n == 0 {
                        return Err(storage_full(path));
                    }
                    let _ = done_tx.send(());
                    Err(Error::Bind {
                        path: path.to_owned(),
                        source: io::Error::from(io::ErrorKind::PermissionDenied),
                    })
                },
                FAST,
                |_| panic!("must not notify when bind did not succeed"),
            )
            .unwrap();
        done_rx.recv_timeout(WAIT).unwrap();
        drop(handle);
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn drop_wakes_and_stops_retry_promptly() {
        let (endpoint, socket, _dir) = test_address();
        let (inputs, _rx) = crossbeam_channel::bounded(4);
        let pending = PendingBind {
            path: socket,
            endpoint,
            inputs,
        };
        let handle = pending
            .start_with(|path, _| Err(storage_full(path)), SLOW, |_| {})
            .unwrap();
        let started = Instant::now();
        drop(handle);
        // Well before the delay ends, with room for a stalled machine.
        assert!(started.elapsed() < SLOW[0] - Duration::from_secs(5));
    }
}
