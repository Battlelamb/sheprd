//! A pane can leave a resumed session and later switch back to it.
use sheprd_chat_protocol::thread::{Error, Lock, ThreadId};
use std::{cell::RefCell, path::PathBuf};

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
    pub(super) fn release_unless(&self, session: Option<&str>) -> Option<Lock> {
        let next = session.and_then(|s| s.parse().ok());
        self.held
            .borrow_mut()
            .take_if(|(id, _)| Some(*id) != next)
            .map(|(_, lock)| lock)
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
        let retiring = pane.release_unless(None);
        assert!(matches!(
            Lock::acquire(dir.path(), &first),
            Err(Error::Locked)
        ));
        drop(retiring);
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
