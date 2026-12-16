//! Bounded non-blocking FIFO queue feeding `pty-holder`'s dedicated PTY writer
//! thread.
//!
//! Client reader threads enqueue `DaemonToHolder::Input` without blocking so
//! subsequent control frames (`Signal`, `Shutdown`, `ReadScrollback`) on the
//! same connection always reach the coordinator even during a large paste into
//! a non-reading foreground process. When a sender overflows the chunk or byte
//! cap, [`PtyInputQueue::push`] returns [`InputQueueError::Full`] so the holder
//! disconnects that overflowing client instead of silently dropping bytes.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, PoisonError},
};

/// Maximum queued PTY input chunks absorbed before disconnecting an overflowing sender.
pub(crate) const MAX_PENDING_INPUT_CHUNKS: usize = 1024;
/// Maximum queued PTY input bytes (16 MiB = one maximum wire frame).
pub(crate) const MAX_PENDING_INPUT_BYTES: usize = sheprd_daemon::holder_protocol::MAX_FRAME_SIZE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputQueueError {
    Closed,
    Full,
}

#[derive(Default)]
struct InputQueueInner {
    chunks: VecDeque<Vec<u8>>,
    closed: bool,
    total_bytes: usize,
}

#[derive(Clone)]
pub(crate) struct PtyInputQueue {
    inner: Arc<(Mutex<InputQueueInner>, Condvar)>,
    max_bytes: usize,
    max_chunks: usize,
}

impl Default for PtyInputQueue {
    fn default() -> Self {
        Self::with_limits(MAX_PENDING_INPUT_CHUNKS, MAX_PENDING_INPUT_BYTES)
    }
}

impl PtyInputQueue {
    pub(crate) fn with_limits(max_chunks: usize, max_bytes: usize) -> Self {
        Self {
            inner: Arc::new((Mutex::new(InputQueueInner::default()), Condvar::new())),
            max_bytes,
            max_chunks,
        }
    }

    pub(crate) fn push(&self, bytes: Vec<u8>) -> Result<(), InputQueueError> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            return Err(InputQueueError::Closed);
        }
        if state.chunks.len() >= self.max_chunks
            || state.total_bytes.saturating_add(bytes.len()) > self.max_bytes
        {
            return Err(InputQueueError::Full);
        }
        state.total_bytes = state.total_bytes.saturating_add(bytes.len());
        state.chunks.push_back(bytes);
        cvar.notify_one();
        Ok(())
    }

    pub(crate) fn pop(&self) -> Option<Vec<u8>> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(chunk) = state.chunks.pop_front() {
                state.total_bytes = state.total_bytes.saturating_sub(chunk.len());
                return Some(chunk);
            }
            if state.closed {
                return None;
            }
            state = cvar.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn close(&self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        state.chunks.clear();
        state.total_bytes = 0;
        cvar.notify_all();
    }
}
