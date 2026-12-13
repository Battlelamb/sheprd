//! A pane can leave a resumed session and later switch back to it.
use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded};
use sheprd_chat_protocol::thread::{Error, Lock, ThreadId};
use std::{cell::RefCell, collections::HashMap, path::PathBuf};

// Fields drop in declaration order. Disconnect only after releasing the file lock.
pub(super) struct Retiring {
    _lock: Lock,
    _done: Sender<()>,
}

#[derive(Default)]
pub(super) struct Retirements(HashMap<ThreadId, Receiver<()>>);

impl Retirements {
    pub(super) fn track(&mut self, (id, lock): (ThreadId, Lock)) -> Retiring {
        self.0
            .retain(|_, done| done.try_recv() == Err(TryRecvError::Empty));
        let (sender, done) = bounded(0);
        self.0.insert(id, done);
        Retiring {
            _lock: lock,
            _done: sender,
        }
    }

    /// Only this pane's own retiring writers can delay a launch. A different
    /// pane's lock must still fail immediately when we try to acquire it.
    pub(super) fn pending(&self, session: Option<&str>) -> Option<Receiver<()>> {
        let done = self.0.get(&session?.parse::<ThreadId>().ok()?)?;
        (done.try_recv() == Err(TryRecvError::Empty)).then(|| done.clone())
    }
}

#[derive(Default)]
pub(super) struct ResumeLock {
    dir: Option<PathBuf>,
    // Shared only between the launch loop and its synchronous Opened callback.
    held: RefCell<Option<(ThreadId, Lock)>>,
}

impl ResumeLock {
    pub(super) fn new() -> Self {
        Self {
            dir: sheprd_chat_protocol::thread::threads_dir().map(|dir| dir.join("resuming")),
            ..Self::default()
        }
    }

    /// A restart or wake of the same session must keep continuous ownership.
    pub(super) fn release_unless(&self, session: Option<&str>) -> Option<(ThreadId, Lock)> {
        let next = session.and_then(|s| s.parse().ok());
        self.held.borrow_mut().take_if(|(id, _)| Some(*id) != next)
    }

    pub(super) fn acquire(&self, session: Option<&str>) -> Result<(), Error> {
        let mut held = self.held.borrow_mut();
        if held.is_none()
            && let Some(dir) = &self.dir
            && let Some(id) = session.and_then(|s| s.parse().ok())
        {
            *held = Some((id, Lock::acquire(dir, &id)?));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_releases_the_old_session_after_stop_and_checks_ownership_on_return()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let pane = ResumeLock {
            dir: Some(dir.path().to_owned()),
            ..ResumeLock::default()
        };
        let first = ThreadId::random();
        let id = first.to_string();
        pane.acquire(Some(&id))?;
        assert!(pane.release_unless(Some(&id)).is_none());
        pane.acquire(Some(&id))?;
        assert!(matches!(
            Lock::acquire(dir.path(), &first),
            Err(Error::Locked)
        ));
        let mut stopping = Retirements::default();
        let retiring = pane.release_unless(None).map(|old| stopping.track(old));
        let ready = stopping
            .pending(Some(&id))
            .ok_or_else(|| anyhow::anyhow!("missing wait"))?;
        assert_eq!(ready.try_recv(), Err(TryRecvError::Empty));
        assert!(stopping.pending(None).is_none());
        assert!(
            stopping
                .pending(Some(&ThreadId::random().to_string()))
                .is_none()
        );
        assert!(matches!(
            Lock::acquire(dir.path(), &first),
            Err(Error::Locked)
        ));
        drop(retiring);
        assert_eq!(ready.try_recv(), Err(TryRecvError::Disconnected));
        assert!(stopping.pending(Some(&id)).is_none());
        pane.acquire(Some(&id))?;
        drop(pane.release_unless(None));
        let other = Lock::acquire(dir.path(), &first)?;
        assert!(matches!(pane.acquire(Some(&id)), Err(Error::Locked)));
        drop(other);
        pane.acquire(Some(&id))?;
        // An in-place reset can open a new session without a process switch.
        drop(pane.release_unless(Some(&ThreadId::random().to_string())));
        Lock::acquire(dir.path(), &first)?;
        Ok(())
    }
}
