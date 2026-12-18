//! One private ledger per task. A short lock serializes concurrent reservations
//! and receipts. A separate lease distinguishes active turns from crashes.
use super::policy::Account;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sheprd_chat_protocol::{
    EndpointId,
    brief::Delegation,
    restore,
    thread::{self, Lock, ThreadId},
};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("budget file unavailable: {0}")]
    Io(#[from] io::Error),
    #[error("invalid budget data: {0}")]
    Data(#[from] serde_json::Error),
    #[error("budget storage busy or unavailable: {0}")]
    Lock(#[from] thread::Error),
    #[error("cannot save budget: {0}")]
    Save(#[from] restore::Error),
    #[error("invalid or missing budget record")]
    Invalid,
    #[error("too many active turns in this budget")]
    Full,
    #[error("Change this shared budget in its root thread {0}")]
    Inherited(ThreadId),
    #[error("extend requires existing limits and equal or higher totals")]
    Extend,
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    let file = match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes)?;
    if bytes.len() > 8192 {
        return Err(Error::Invalid);
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

#[derive(Serialize, Deserialize)]
struct Link {
    started_ms: u64,
    root: ThreadId,
}

pub(super) struct Store {
    dir: PathBuf,
    pub(super) member: ThreadId,
}

impl Store {
    pub(super) fn new(dir: &Path, member: ThreadId) -> Self {
        Self {
            dir: dir.join("budgets-v1"),
            member,
        }
    }

    pub(super) fn root(&self) -> Result<ThreadId, Error> {
        Ok(read(&self.dir.join(format!("{}.root", self.member)))?.unwrap_or(self.member))
    }

    pub(super) fn inherit(&self, parent: &Delegation) -> Result<(), Error> {
        if let Some(root) = self.parent(parent)? {
            if self.root()? != self.member
                || self.load(self.member)?.is_some()
                || self.load(root)?.is_none()
            {
                return Err(Error::Invalid);
            }
            restore::write_private(
                &self.dir,
                &self.dir.join(format!("{}.root", self.member)),
                &serde_json::to_vec(&root)?,
            )?;
        }
        Ok(())
    }

    fn link(&self, endpoint: &EndpointId) -> PathBuf {
        self.dir.join(format!("{}.parent", endpoint.as_str()))
    }

    pub(super) fn publish(
        &self,
        endpoint: &EndpointId,
        started_ms: u64,
        root: ThreadId,
    ) -> Result<(), Error> {
        // The desktop can pass the original ancestor's turn to grandchildren
        // long after that turn has finished. Bound these recent links by endpoint.
        let mut links = self.links(endpoint)?;
        links.retain(|link| link.started_ms != started_ms);
        links.truncate(63);
        links.insert(0, Link { started_ms, root });
        let link = serde_json::to_vec(&links)?;
        Ok(restore::write_private(
            &self.dir,
            &self.link(endpoint),
            &link,
        )?)
    }

    fn links(&self, endpoint: &EndpointId) -> Result<Vec<Link>, Error> {
        Ok(read(&self.link(endpoint))?.unwrap_or_default())
    }

    fn parent(&self, parent: &Delegation) -> Result<Option<ThreadId>, Error> {
        Ok(self
            .links(&parent.endpoint)?
            .into_iter()
            .find(|link| link.started_ms == parent.started_ms)
            .map(|link| link.root))
    }

    pub(super) fn load(&self, root: ThreadId) -> Result<Option<Account>, Error> {
        let account = read::<Account>(&self.dir.join(format!("{root}.json")))?;
        if account
            .as_ref()
            .is_some_and(|a| a.thread != root || a.pending().len() > 64)
        {
            return Err(Error::Invalid);
        }
        Ok(account)
    }

    pub(super) fn lease(&self) -> Result<Lock, Error> {
        Ok(Lock::acquire(&self.dir.join("active"), &self.member)?)
    }

    pub(super) fn update<T>(
        &self,
        root: ThreadId,
        create: bool,
        edit: impl FnOnce(&mut Account) -> Result<T, Error>,
    ) -> Result<(Account, T), Error> {
        let mut attempts = 0;
        let _guard = loop {
            match Lock::acquire(&self.dir, &root) {
                Err(thread::Error::Locked) if attempts < 10 => {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(2));
                }
                result => break result?,
            }
        };
        let mut a = match self.load(root)? {
            Some(a) => a,
            None if create => Account::new(root),
            None => return Err(Error::Invalid),
        };
        // A process that died after reservation cannot prove its final usage.
        for id in a.pending().to_vec() {
            match Lock::acquire(&self.dir.join("active"), &id) {
                Ok(_) => a.finish(id, None, None),
                Err(thread::Error::Locked) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let result = edit(&mut a)?;
        restore::write_private(
            &self.dir,
            &self.dir.join(format!("{root}.json")),
            &serde_json::to_vec(&a)?,
        )?;
        Ok((a, result))
    }
}
