//! Sheprd's reservations, held at the machine broker too.
//!
//! Agents outside Sheprd claim virtual machines through the broker, and the
//! VM app shows and takes over what it knows. So while a broker answers, each
//! reservation here also holds a lease there, and the broker's refusal refuses
//! the claim. With none running, reservations work alone.
//!
//! The leases are short and renewed while the reservation lasts, so they lapse
//! by themselves when Sheprd quits.

use super::{Instant, Reservations, owner};
use crate::{
    control::protocol::{Caller, ErrorCode, Response, Via},
    machine::Name,
};
use gpui::{App, AsyncApp, BorrowAppContext as _};
use sheprd_machine_broker_client::{
    Client, Error,
    protocol::{
        ClaimTarget, ErrorCode as Code, LeaseId, LeasePolicy, MAX_OWNER_BYTES, Owner, OwnerKind,
    },
    workspace::context_of,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const TTL_SECONDS: u64 = 60;
/// How soon a person taking a machine over in the VM app stops its agent here.
const RENEW_INTERVAL: Duration = Duration::from_secs(2);
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a claim looks whether the one before it is answered.
const CLAIM_POLL: Duration = Duration::from_millis(25);

/// A lease at the broker, and the machine it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Lease {
    machine: String,
    id: LeaseId,
}

/// A reservation's other half.
#[derive(Debug, Default)]
pub(super) struct Shared {
    /// Whom the broker is told holds it, once it was claimed there.
    owner: Option<Owner>,
    pub(super) lease: Option<Lease>,
    pub(super) state: State,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum State {
    #[default]
    Driving,
    /// A person is using the machine and will hand it back.
    Paused(String),
    /// The broker gave the machine to someone else. Kept so its owner hears
    /// why, instead of driving on without a claim.
    Ended(String),
}

/// Who asks, as shown to people and other agents.
pub(super) struct Who {
    id: String,
    label: String,
    /// The folder they work in, whose checkout names the project.
    folder: Option<PathBuf>,
}

impl Who {
    pub(super) fn of(caller: &Caller, cx: &mut App) -> Self {
        let pane = crate::control::origin(caller.pane_id.as_deref(), caller.terminal_id.as_deref())
            .map(std::borrow::Cow::into_owned);
        let window = crate::control::server::window_for(caller, cx).ok();
        let (agent, folder) = pane
            .as_deref()
            .zip(window)
            .and_then(|(pane, window)| {
                window
                    .read_with(cx, |view, _| {
                        (view.pane_agent(pane), view.pane_folder(pane))
                    })
                    .ok()
            })
            .unwrap_or_default();
        let owned = pane.as_deref().unwrap_or("app");
        // i18n: data
        let (id, label) = match &caller.via {
            Some(Via::Lend { borrower, owner }) => (
                format!("sheprd-lent:{borrower}:{owner}"),
                format!("Agent on {borrower}"),
            ),
            Some(Via::Mcp { client, session }) => (
                format!("sheprd-mcp:{}", session.as_deref().unwrap_or(owned)),
                client.clone().unwrap_or_else(|| "MCP client".into()),
            ),
            None => (
                format!("sheprd:{owned}"),
                agent.unwrap_or_else(|| "Sheprd terminal".into()),
            ),
        };
        Self { id, label, folder }
    }

    /// Reads the folder's Git files, so off the UI thread.
    fn owner(self) -> Owner {
        let owner = Owner {
            id: bounded(&self.id),
            label: bounded(&self.label),
            kind: OwnerKind::Agent,
            context: None,
        };
        owner.with_context(self.folder.as_deref().and_then(context_of))
    }
}

/// `text` as the broker takes it: printable, and at most so long.
fn bounded(text: &str) -> String {
    let mut kept = String::new();
    for letter in text.chars().filter(|letter| !letter.is_control()) {
        if kept.len() + letter.len_utf8() > MAX_OWNER_BYTES {
            break;
        }
        kept.push(letter);
    }
    if kept.trim().is_empty() {
        return "Agent".into(); // i18n: data
    }
    kept
}

/// Where the broker listens. Tests never reach the developer's own.
fn socket() -> Option<PathBuf> {
    #[cfg(test)]
    return None;
    #[cfg(not(test))]
    sheprd_machine_broker_client::paths::default_socket_path().ok()
}

/// What became of a claim at the broker.
#[derive(Debug, PartialEq, Eq)]
enum Claimed {
    Held(LeaseId),
    /// None runs: the reservation here stands alone.
    NoBroker,
    /// Someone else has it.
    Refused(String),
    /// One runs, but did not grant it. It may know of someone who has it.
    Failed(String),
}

fn connect(socket: &Path, owner: &Owner) -> Result<Client, Error> {
    let mut client = Client::connect(socket)?;
    client.set_timeouts(WRITE_TIMEOUT, READ_TIMEOUT)?;
    client.hello(owner.clone())?;
    Ok(client)
}

fn claim_at(socket: &Path, machine: &str, owner: &Owner) -> Claimed {
    let claimed = connect(socket, owner).and_then(|mut client| {
        let policy = LeasePolicy {
            ttl_seconds: TTL_SECONDS,
            ..LeasePolicy::default()
        };
        let target = ClaimTarget::Machine {
            name: machine.to_owned(),
        };
        match client.claim(target, owner.clone(), policy) {
            // Someone at this machine's tab in Sheprd. They let their own
            // agents use it, as before there was a broker.
            Err(error)
                if error.broker_code() == Some(Code::Busy)
                    && held_by_this_app(&mut client, machine) =>
            {
                let person = crate::machine::broker::sheprd_human_owner();
                let lease = client.take_over_preserving(machine, person, Some(TTL_SECONDS))?;
                client.handoff(&lease.lease_id, owner.clone(), Some(TTL_SECONDS))
            }
            claimed => claimed,
        }
    });
    match claimed {
        Ok(lease) => Claimed::Held(lease.lease_id),
        Err(Error::Broker {
            code: Code::Busy,
            message,
        }) => Claimed::Refused(message),
        Err(error @ Error::Unavailable { .. }) => {
            tracing::debug!(machine, %error, "Machine claimed without the broker");
            Claimed::NoBroker
        }
        Err(error) => {
            tracing::warn!(machine, %error, "The broker did not grant the machine");
            Claimed::Failed(format!("the machine broker did not grant it ({error})")) // i18n: data
        }
    }
}

/// Whether the machine is held only for the person at Sheprd, with no agent
/// from elsewhere waiting to have it back.
fn held_by_this_app(client: &mut Client, machine: &str) -> bool {
    let person = crate::machine::broker::sheprd_human_owner();
    client.list_machines().is_ok_and(|machines| {
        machines.iter().any(|item| {
            item.name == machine
                && item.parked.is_none()
                && item
                    .driver
                    .as_ref()
                    .is_some_and(|lease| lease.owner.id == person.id)
        })
    })
}

/// Claims at the broker what `caller` has just reserved here, and returns the
/// refusal if the broker gives one, with the reservation undone.
pub(super) async fn claim(
    caller: &Caller,
    name: &Name,
    who: Who,
    cx: &mut AsyncApp,
) -> Option<Response> {
    let socket = socket()?;
    let machine = name.as_str().to_owned();
    let ended = loop {
        let next = cx.update(|cx| {
            cx.default_global::<Reservations>()
                .begin_claim(caller, &machine)
        });
        match next {
            Next::Ask(ended) => break ended,
            Next::Done(answer) => return answer,
            Next::Wait => cx.background_executor().timer(CLAIM_POLL).await,
        }
    };
    let (owner, claimed) = cx
        .background_executor()
        .spawn({
            let machine = machine.clone();
            async move {
                run(&socket, ended.into_iter().map(Errand::Release).collect());
                let owner = who.owner();
                let claimed = claim_at(&socket, &machine, &owner);
                (owner, claimed)
            }
        })
        .await;
    cx.update(|cx| {
        cx.default_global::<Reservations>()
            .claimed(caller, &machine, owner, claimed)
    })
}

/// What a claim does next about the broker.
enum Next {
    /// Ask it, once these leases on the machine are given back.
    Ask(Vec<Lease>),
    /// It is being asked for the same machine: its answer decides.
    Wait,
    Done(Option<Response>),
}

impl Reservations {
    /// Starts asking the broker for `machine`, one claim at a time: of two at
    /// once it would refuse one, and undo what the other had won.
    fn begin_claim(&mut self, caller: &Caller, machine: &str) -> Next {
        if self.2.contains(machine) {
            return Next::Wait;
        }
        let mine = owner(caller);
        let Some(reservation) = self
            .0
            .get(machine)
            .filter(|reservation| Some(&reservation.owner) == mine.as_ref())
        else {
            // The claim this one waited for was refused, or released.
            return Next::Done(Some(Response::error(
                ErrorCode::Busy,
                format!("{machine} is no longer reserved for you. Claim it again"),
            )));
        };
        if reservation.shared.lease.is_some() {
            return Next::Done(reservation.held_up(machine));
        }
        self.2.insert(machine.to_owned());
        let (ended, others) = self.1.drain(..).partition(|lease| lease.machine == machine);
        self.1 = others;
        Next::Ask(ended)
    }

    /// Applies the broker's answer to a reservation made just before.
    fn claimed(
        &mut self,
        caller: &Caller,
        machine: &str,
        broker_owner: Owner,
        claimed: Claimed,
    ) -> Option<Response> {
        self.2.remove(machine);
        let mine = owner(caller);
        let reservation = self
            .0
            .get_mut(machine)
            .filter(|reservation| Some(&reservation.owner) == mine.as_ref());
        match (claimed, reservation) {
            (Claimed::Held(id), Some(reservation)) if reservation.shared.lease.is_none() => {
                reservation.shared.owner = Some(broker_owner);
                reservation.shared.lease = Some(Lease {
                    machine: machine.to_owned(),
                    id,
                });
                None
            }
            // Released meanwhile, or claimed twice at once: one lease too many.
            (Claimed::Held(id), _) => {
                self.1.push(Lease {
                    machine: machine.to_owned(),
                    id,
                });
                None
            }
            // Kept for when a broker starts.
            (Claimed::NoBroker, Some(reservation)) => {
                reservation.shared.owner = Some(broker_owner);
                None
            }
            (Claimed::NoBroker, None) => None,
            (Claimed::Failed(reason), reservation) => {
                if reservation.is_some() {
                    self.remove(machine);
                }
                Some(Response::error(
                    ErrorCode::Failed,
                    format!("Cannot reserve {machine}: {reason}"),
                ))
            }
            (Claimed::Refused(message), reservation) => {
                if reservation.is_some() {
                    self.remove(machine);
                }
                Some(Response::error(ErrorCode::Busy, message))
            }
        }
    }

    /// What to say to the broker now.
    fn errands(&mut self, now: Instant) -> Vec<Errand> {
        self.prune(now);
        let mut errands: Vec<Errand> = self.1.drain(..).map(Errand::Release).collect();
        for (machine, reservation) in &self.0 {
            let shared = &reservation.shared;
            if matches!(shared.state, State::Ended(_)) {
                continue;
            }
            // A claim that is under way brings its own answer.
            if shared.lease.is_none() && self.2.contains(machine) {
                continue;
            }
            if let Some(owner) = &shared.owner {
                errands.push(Errand::Keep {
                    machine: machine.clone(),
                    owner: owner.clone(),
                    lease: shared.lease.as_ref().map(|lease| lease.id.clone()),
                });
            }
        }
        // Without a lease, keeping it is a claim like any other.
        for errand in &errands {
            if let Errand::Keep {
                machine,
                lease: None,
                ..
            } = errand
            {
                self.2.insert(machine.clone());
            }
        }
        errands
    }

    fn settle(&mut self, news: News) {
        let News {
            machine,
            owner,
            before,
            kept,
        } = news;
        if before.is_none() {
            self.2.remove(&machine);
        }
        let current = self.0.get_mut(&machine).filter(|reservation| {
            let shared = &reservation.shared;
            // The lease alone does not tell: before it has one, a reservation
            // someone else made meanwhile looks the same.
            shared.owner.as_ref() == Some(&owner)
                && shared.lease.as_ref().map(|lease| &lease.id) == before.as_ref()
        });
        let Some(reservation) = current else {
            // It changed hands here while the broker was asked.
            if let Kept::Reclaimed(id) = kept {
                self.1.push(Lease { machine, id });
            }
            return;
        };
        let shared = &mut reservation.shared;
        match kept {
            Kept::Driving => shared.state = State::Driving,
            Kept::Paused(reason) => shared.state = State::Paused(reason),
            Kept::Reclaimed(id) => {
                shared.lease = Some(Lease { machine, id });
                shared.state = State::Driving;
            }
            Kept::Withheld(reason) => {
                shared.lease = None;
                shared.state = State::Paused(reason);
            }
            Kept::Ended(reason) => {
                shared.lease = None;
                shared.state = State::Ended(reason);
            }
            // Whoever had it paused went with the broker.
            Kept::NoBroker => {
                shared.lease = None;
                shared.state = State::Driving;
            }
            Kept::Unsure => {}
        }
    }

    /// The machines whose broker lease is a Sheprd agent's.
    fn shared_machines(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, reservation)| reservation.shared.lease.is_some())
            .map(|(machine, _)| machine.clone())
            .collect()
    }
}

enum Errand {
    Release(Lease),
    Keep {
        machine: String,
        owner: Owner,
        lease: Option<LeaseId>,
    },
}

struct News {
    machine: String,
    /// In whose name it was asked, and so whose lease a new one is.
    owner: Owner,
    /// The lease asked about, so an answer that comes late changes nothing.
    before: Option<LeaseId>,
    kept: Kept,
}

#[derive(Debug, PartialEq, Eq)]
enum Kept {
    Driving,
    Paused(String),
    Reclaimed(LeaseId),
    /// A broker runs but does not grant it, so its owner waits: ask again.
    Withheld(String),
    Ended(String),
    NoBroker,
    /// It did not answer in time; ask again.
    Unsure,
}

fn keep_at(socket: &Path, machine: &str, owner: &Owner, lease: Option<&LeaseId>) -> Kept {
    if let Some(lease) = lease {
        let renewed =
            connect(socket, owner).and_then(|mut client| client.renew(lease, Some(TTL_SECONDS)));
        match renewed {
            Ok(lease) => {
                return match lease.paused_for_human {
                    Some(reason) => Kept::Paused(reason),
                    None => Kept::Driving,
                };
            }
            Err(Error::Unavailable { .. }) => return Kept::NoBroker,
            Err(error) => match error.broker_code() {
                Some(Code::Preempted) => return Kept::Ended("someone took it over".into()), // i18n: data
                // A broker that restarted knows no leases: claim again.
                Some(Code::LeaseExpired) => {}
                _ => return Kept::Unsure,
            },
        }
    }
    match claim_at(socket, machine, owner) {
        Claimed::Held(id) => Kept::Reclaimed(id),
        Claimed::Refused(message) => Kept::Ended(message),
        Claimed::Failed(reason) => Kept::Withheld(reason),
        Claimed::NoBroker => Kept::NoBroker,
    }
}

fn run(socket: &Path, errands: Vec<Errand>) -> Vec<News> {
    let mut news = Vec::new();
    for errand in errands {
        match errand {
            Errand::Release(lease) => {
                let released = Client::connect(socket).and_then(|mut client| {
                    client.set_timeouts(WRITE_TIMEOUT, READ_TIMEOUT)?;
                    client.release(&lease.id)
                });
                // It lapses by itself within the minute.
                if let Err(error) = released {
                    tracing::debug!(machine = lease.machine, %error, "Lease left to lapse");
                }
            }
            Errand::Keep {
                machine,
                owner,
                lease,
            } => {
                let kept = keep_at(socket, &machine, &owner, lease.as_ref());
                news.push(News {
                    machine,
                    owner,
                    before: lease,
                    kept,
                });
            }
        }
    }
    news
}

/// Set while the loop below runs, so there is one.
struct KeepingUp;
impl gpui::Global for KeepingUp {}

/// Renews and releases the leases in step with the reservations, until none
/// are left. Call it after a change to either.
pub(super) fn keep_up(cx: &mut App) {
    let Some(socket) = socket() else { return };
    if cx.has_global::<KeepingUp>() {
        return;
    }
    cx.set_global(KeepingUp);
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            let errands = cx.update(|cx| {
                let reservations = cx.default_global::<Reservations>();
                let errands = reservations.errands(Instant::now());
                let done = errands.is_empty() && reservations.0.is_empty();
                crate::machine::broker::set_own(reservations.shared_machines());
                if done {
                    cx.remove_global::<KeepingUp>();
                }
                (!done).then_some(errands)
            });
            let Some(errands) = errands else { return };
            let socket = socket.clone();
            let news = cx
                .background_executor()
                .spawn(async move { run(&socket, errands) })
                .await;
            cx.update(|cx| {
                cx.update_global::<Reservations, _>(|reservations, _| {
                    for item in news {
                        reservations.settle(item);
                    }
                    crate::machine::broker::set_own(reservations.shared_machines());
                });
            });
            cx.background_executor().timer(RENEW_INTERVAL).await;
        }
    })
    .detach();
}

#[cfg(all(test, unix))]
mod tests;
