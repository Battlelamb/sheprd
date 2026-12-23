//! Holds a person's input back until the broker says that they still drive.
//!
//! The service that runs a machine takes input by the machine's name, and
//! knows nothing of leases. The ones [`super::HumanLeases`] publishes may be
//! seconds old, so an old window would go on typing after someone else took
//! over. Letting go of a key or a button always passes, or the guest would go
//! on holding it.

use crate::controller::HUMAN_LEASE_TTL_SECONDS;
use sheprd_machine_broker_client::{
    Client, Error,
    protocol::{ErrorCode, LeaseId},
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::mpsc::{self, Sender},
    thread,
    time::{Duration, Instant},
};

/// How much input waits at most, for a broker that does not answer.
const MOST_WAITING: usize = 512;
/// An answer older than this is asked for again.
const FRESH: Duration = Duration::from_millis(100);
const TIMEOUT: Duration = Duration::from_secs(2);

/// Input in the order it was made, with the lease each piece needs. `None`
/// needs none: it only lets go.
#[derive(Debug)]
pub struct Gate<T> {
    waiting: VecDeque<(Option<LeaseId>, T)>,
    asking: Option<LeaseId>,
}

impl<T> Default for Gate<T> {
    fn default() -> Self {
        Self {
            waiting: VecDeque::new(),
            asking: None,
        }
    }
}

impl<T> Gate<T> {
    /// Adds `item`, and says what may pass at once.
    pub fn push(&mut self, lease: Option<LeaseId>, item: T) -> Option<T> {
        if lease.is_none() && self.waiting.is_empty() {
            return Some(item);
        }
        if lease.is_none() || self.waiting.len() < MOST_WAITING {
            self.waiting.push_back((lease, item));
        }
        None
    }

    /// The lease to ask the broker about now, if any.
    pub fn ask(&mut self) -> Option<LeaseId> {
        if self.asking.is_some() {
            return None;
        }
        self.asking = self.waiting.front()?.0.clone();
        self.asking.clone()
    }

    /// Takes the answer about the lease last asked for, and says what passes.
    pub fn answer(&mut self, answer: &Answer) -> Vec<T> {
        let Some(asked) = self.asking.take() else {
            return Vec::new();
        };
        let holds = match answer {
            Answer::Holds { at } if at.elapsed() > FRESH => return Vec::new(),
            Answer::Holds { .. } => true,
            Answer::Lost | Answer::Unknown => false,
        };
        let mut passed = Vec::new();
        while let Some((lease, item)) = self
            .waiting
            .pop_front_if(|(lease, _)| lease.as_ref().is_none_or(|lease| *lease == asked))
        {
            if holds || lease.is_none() {
                passed.push(item);
            }
        }
        passed
    }

    /// Ends it: only what lets go still passes.
    pub fn close(&mut self) -> Vec<T> {
        self.asking = None;
        self.waiting
            .drain(..)
            .filter_map(|(lease, item)| lease.is_none().then_some(item))
            .collect()
    }
}

/// What the broker says about a lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Holds {
        /// When it was asked, so before anything that followed.
        at: Instant,
    },
    /// Someone else drives, or nobody.
    Lost,
    /// It did not say, so nothing passes.
    Unknown,
}

/// Asks the broker at `socket` about each lease on `machine` sent to it, on a
/// thread that ends once the sender is gone. `None` if it cannot start.
pub fn checker(
    socket: PathBuf,
    machine: String,
    answered: impl Fn(LeaseId, Answer) + Send + 'static,
) -> Option<Sender<LeaseId>> {
    let (asks, asked) = mpsc::channel::<LeaseId>();
    thread::Builder::new()
        .name("vm-menubar-input".into())
        .spawn(move || {
            let mut broker = Broker::new(socket);
            for lease in asked {
                let answer = broker.check(&machine, &lease);
                answered(lease, answer);
            }
        })
        .inspect_err(|error| tracing::warn!(%error, "Input cannot reach the machine"))
        .ok()?;
    Some(asks)
}

struct Broker {
    socket: PathBuf,
    client: Option<Client>,
    /// It is too old to know [`Client::check_lease`].
    old: bool,
}

impl Broker {
    fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            client: None,
            old: false,
        }
    }

    fn check(&mut self, machine: &str, lease: &LeaseId) -> Answer {
        // Again when the broker restarted, or turned out to be an old one.
        for _ in 0..3 {
            let at = Instant::now();
            match self.ask(lease) {
                Ok(on) if on == machine => return Answer::Holds { at },
                Ok(_) => return Answer::Lost,
                Err(error) => match error.broker_code() {
                    Some(ErrorCode::LeaseExpired | ErrorCode::Paused | ErrorCode::Preempted) => {
                        return Answer::Lost;
                    }
                    code => {
                        tracing::debug!(machine, %error, "Lease not checked");
                        self.client = None;
                        self.old |= code == Some(ErrorCode::InvalidRequest);
                        if matches!(error, Error::Unavailable { .. }) {
                            self.old = false;
                            return Answer::Unknown;
                        }
                    }
                },
            }
        }
        Answer::Unknown
    }

    /// The machine the lease is on.
    fn ask(&mut self, lease: &LeaseId) -> Result<String, Error> {
        let client = match &mut self.client {
            Some(client) => client,
            none => none.insert(connect(&self.socket)?),
        };
        let lease = if self.old {
            client.renew(lease, Some(HUMAN_LEASE_TTL_SECONDS))
        } else {
            client.check_lease(lease)
        };
        lease.map(|lease| lease.machine)
    }
}

fn connect(socket: &Path) -> Result<Client, Error> {
    let mut client = Client::connect(socket)?;
    client.set_timeouts(TIMEOUT, TIMEOUT)?;
    Ok(client)
}

#[cfg(test)]
mod tests;
