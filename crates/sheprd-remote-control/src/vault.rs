//! Deliveries from a paired phone, either for a pending chat request or
//! directly to this computer. Only the destination holds the value. The
//! ledger, receipts and audit log contain metadata alone.

mod audit;
pub(crate) mod cli;
mod commands;
mod deliver;
mod env_file;
mod ledger;
mod receipts;
mod remove;
pub(crate) mod requests;

pub(crate) use deliver::deliver;
pub(crate) use receipts::tell;
pub(crate) use remove::{held, remove};
pub(crate) use requests::pending;

use crate::control::vault::{Answered, Offer};
use commands::Commands;
use ledger::Ledger;
use sheprd_credentials::Store;
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};

/// Answered requests remembered until their receipt is in the transcript.
const MAX_ANSWERED: usize = 256;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    // keep-sorted start
    #[error("could not start the command")]
    Exec(#[source] std::io::Error),
    #[error("no state directory, pass --state-dir")]
    NoStateDir,
    #[error("could not print the vault report")]
    Output(#[source] std::io::Error),
    #[error("could not read what the vault wrote on this computer")]
    Read(#[source] std::io::Error),
    #[error("could not save what the vault wrote on this computer")]
    Save(#[from] crate::app::Error),
    #[error(
        "what the vault wrote on this computer is recorded in a form this version does not read"
    )]
    Unreadable(#[source] serde_json::Error),
    #[error(transparent)]
    Writer(#[from] sheprd_credentials::writer::Error),
    // keep-sorted end
}

/// The daemon's side of the vault.
pub(crate) struct Vault {
    /// `STATE_DIR/vault`, owner only, made by the first write.
    dir: PathBuf,
    /// Where `keychain:` values go.
    store: Store,
    /// Held across a whole delivery or removal, so a request is answered
    /// once and the record matches the files.
    changing: Mutex<()>,
    answered: Mutex<VecDeque<String>>,
    /// The `sheprd modal secret` cards open in Sheprd.
    pub(crate) commands: Commands,
    /// When each request now pending was first seen, in Unix seconds.
    seen: Mutex<HashMap<String, u64>>,
}

impl Vault {
    pub(crate) fn new(state_dir: &Path, store: Store) -> Self {
        Self {
            dir: state_dir.join("vault"),
            store,
            changing: Mutex::default(),
            answered: Mutex::default(),
            commands: Commands::default(),
            seen: Mutex::default(),
        }
    }

    fn changing(&self) -> MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ledger(&self) -> Result<Ledger, Error> {
        Ledger::load(&self.dir)
    }

    /// Where `keychain:` values go when the store is a private file.
    fn credentials(&self) -> PathBuf {
        self.dir.join("keychain")
    }

    /// Takes Sheprd's open cards, and says which of them phones answered. A
    /// card being answered in Sheprd waits for a delivery under way.
    pub(crate) fn offered(&self, offer: Offer) -> Vec<Answered> {
        let _changing = offer.taking.is_some().then(|| self.changing());
        self.commands.offer(offer, Instant::now())
    }

    fn mark_answered(&self, id: &str) {
        let mut answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        if answered.len() >= MAX_ANSWERED {
            answered.pop_front();
        }
        answered.push_back(id.to_owned());
    }

    fn is_answered(&self, id: &str) -> bool {
        self.answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|answered| answered == id)
    }

    /// When each of `ids`, all that are pending, was first seen.
    fn first_seen(&self, ids: &[String], now: u64) -> Vec<u64> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.retain(|id, _| ids.contains(id));
        ids.iter()
            .map(|id| *seen.entry(id.clone()).or_insert(now))
            .collect()
    }
}

fn now_secs() -> u64 {
    crate::web::now_ms() / 1000
}
