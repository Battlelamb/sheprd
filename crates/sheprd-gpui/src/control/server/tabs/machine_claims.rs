//! Pane-owned reservations, serialized by the app thread across all windows.
use crate::control::{
    protocol::{Caller, ErrorCode, Response, Via, tabs::TabOp},
    server::socket,
};
use gpui::App;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod shared;
#[cfg(all(test, not(any(target_os = "macos", target_os = "linux"))))]
#[path = "machine_claims/unshared.rs"]
mod shared;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn serve(_: Caller, _: TabOp, incoming: socket::Incoming, _: &mut App) {
    incoming.respond(Response::error(
        ErrorCode::Unsupported,
        "Virtual machines require Apple silicon macOS or Linux with KVM",
    ));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn serve(caller: Caller, op: TabOp, incoming: socket::Incoming, cx: &mut App) {
    use crate::machine;
    let (name, release) = match op {
        TabOp::MachineClaim { name } => (name, false),
        TabOp::MachineRelease { name } => (name, true),
        _ => return,
    };
    if owner(&caller).is_none() {
        return incoming.respond(Response::error(
            ErrorCode::InvalidRequest,
            "Reserve from a Herdr pane or core terminal",
        ));
    }
    let name = match machine::Name::try_from(name) {
        Ok(name) => name,
        Err(error) => {
            return incoming.respond(Response::error(
                ErrorCode::InvalidRequest,
                error.to_string(),
            ));
        }
    };
    let read = cx
        .background_executor()
        .spawn(async { (machine::list(), machine::lend::Survey::read()) });
    let who = (!release).then(|| shared::Who::of(&caller, cx));
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let (listed, survey) = read.await;
        let mut response = cx.update(|cx| match listed {
            Ok(listed) if listed.iter().any(|item| item.name == name) => {
                if !release && let Some(refusal) = not_lending(&caller, survey, cx) {
                    return refusal;
                }
                let capacity = survey.capacity(machine::capacity().in_use);
                cx.default_global::<Reservations>().change(
                    &caller,
                    name.as_str(),
                    release,
                    Instant::now(),
                    machine::check_capacity_in(&name, capacity),
                )
            }
            Ok(_) => Response::error(ErrorCode::NotFound, "No such virtual machine"),
            Err(error) => Response::error(ErrorCode::Failed, error.to_string()),
        });
        // Agents outside Sheprd claim through the broker, which has the last
        // word on who drives.
        if matches!(response, Response::Done { .. })
            && let Some(who) = who
            && let Some(refusal) = shared::claim(&caller, &name, who, cx).await
        {
            response = refusal;
        }
        if matches!(response, Response::Done { .. }) {
            cx.update(|cx| {
                let pane = crate::control::origin(
                    caller.pane_id.as_deref(),
                    caller.terminal_id.as_deref(),
                )
                .map(std::borrow::Cow::into_owned);
                if release {
                    machine::live::note_pane_release(pane, name.as_str(), None, cx);
                } else {
                    machine::live::note_pane_use(pane, name.to_string(), None, true, cx);
                }
                shared::keep_up(cx);
                cx.refresh_windows();
            });
        }
        incoming.respond(response);
    })
    .detach();
}

/// The refusal of another computer's claim or start while this Mac does
/// not lend, from what `survey` read; `None` for local callers.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn not_lending(
    caller: &Caller,
    survey: crate::machine::lend::Survey,
    cx: &App,
) -> Option<Response> {
    caller.via.as_ref()?.lend()?;
    let sheprd = crate::machine::capacity().in_use;
    let reason = survey
        .lending(crate::control::server::relay::lends(cx), sheprd)
        .reason()?;
    Some(Response::error(
        ErrorCode::Unsupported,
        format!("This computer does not lend its virtual machines: {reason}"),
    ))
}

/// Normalize on a worker before checking the app-thread reservation and
/// dispatching a filesystem mutation. Never check the caller's raw spelling.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn guarded(
    caller: Caller,
    name: String,
    incoming: socket::Incoming,
    cx: &mut App,
    run: impl FnOnce(&Caller, String, socket::Incoming, &mut App) + 'static,
) {
    let read = cx.background_executor().spawn(async move {
        let name = crate::machine::Name::try_from(name)?;
        crate::machine::resolve_name(&name)
    });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let resolved = read.await;
        cx.update(|cx| match resolved {
            Ok(name) => {
                if let Some(response) = check(&caller, name.as_str(), cx) {
                    incoming.respond(response);
                } else {
                    run(&caller, name.to_string(), incoming, cx);
                }
            }
            Err(error) => {
                let code = match &error {
                    crate::machine::Error::InvalidName => ErrorCode::InvalidRequest,
                    crate::machine::Error::NotInstalled(_) => ErrorCode::NotFound,
                    crate::machine::Error::Read { source, .. }
                        if source.kind() == std::io::ErrorKind::NotFound =>
                    {
                        ErrorCode::NotFound
                    }
                    _ => ErrorCode::Failed,
                };
                incoming.respond(Response::error(code, error.to_string()));
            }
        });
    })
    .detach();
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn guarded(
    _: Caller,
    _: String,
    incoming: socket::Incoming,
    _: &mut App,
    _: impl FnOnce(&Caller, String, socket::Incoming, &mut App) + 'static,
) {
    incoming.respond(Response::error(
        ErrorCode::Unsupported,
        "Virtual machines require Apple silicon macOS or Linux with KVM",
    ));
}

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(15 * 60);

#[cfg(any(target_os = "macos", target_os = "linux", test))]
#[derive(Debug, PartialEq, Eq)]
struct Owner {
    daemon: Option<String>,
    pane: Option<String>,
    terminal: Option<String>,
    /// The computer and the pane there that borrowed the machine through
    /// `machine lend`; never set with the fields above.
    borrower: Option<String>,
    /// The `sheprd mcp` process an MCP client reserved through; never set
    /// with the fields above, so a pane and an MCP client in it differ.
    session: Option<String>,
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn owner(caller: &Caller) -> Option<Owner> {
    if let Some((borrower, owner)) = caller.via.as_ref().and_then(|via| via.lend()) {
        return Some(Owner {
            daemon: None,
            pane: None,
            terminal: None,
            borrower: Some(format!("{borrower} ({owner})")),
            session: None,
        });
    }
    if let Some(Via::Mcp {
        session: Some(session),
        ..
    }) = &caller.via
    {
        return Some(Owner {
            daemon: None,
            pane: None,
            terminal: None,
            borrower: None,
            session: Some(session.clone()),
        });
    }
    if caller.pane_id.is_none() && caller.terminal_id.is_none() {
        return None;
    }
    Some(Owner {
        daemon: caller.daemon_socket.clone(),
        pane: caller.pane_id.clone(),
        terminal: caller.terminal_id.clone(),
        borrower: None,
        session: None,
    })
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
struct Reservation {
    owner: Owner,
    until: Instant,
    /// The same claim at the machine broker.
    shared: shared::Shared,
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
impl Reservation {
    /// Why its owner may not drive just now, though the claim is theirs.
    fn held_up(&self, name: &str) -> Option<Response> {
        let message = match &self.shared.state {
            shared::State::Driving => return None,
            shared::State::Paused(reason) => {
                format!("{name} is paused: {reason}. Your claim is kept; claim again with --wait")
            }
            shared::State::Ended(reason) => {
                format!("{name} is no longer yours: {reason}. Claim it again to go on")
            }
        };
        Some(Response::error(ErrorCode::Busy, message))
    }

    fn describe(&self, now: Instant) -> String {
        if let Some(borrower) = &self.owner.borrower {
            return format!(
                "busy: borrowed by {borrower} ({}s remaining)",
                self.until.saturating_duration_since(now).as_secs()
            );
        }
        if self.owner.session.is_some() {
            return format!(
                "busy: reserved by an MCP client ({}s remaining)",
                self.until.saturating_duration_since(now).as_secs()
            );
        }
        format!(
            "busy: pane {}, terminal {} ({}s remaining)",
            self.owner.pane.as_deref().unwrap_or("-"),
            self.owner.terminal.as_deref().unwrap_or("-"),
            self.until.saturating_duration_since(now).as_secs()
        )
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
#[derive(Default)]
struct Reservations(
    BTreeMap<String, Reservation>,
    /// Leases to give back to the broker.
    Vec<shared::Lease>,
    /// The machines the broker is being asked for right now.
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    std::collections::BTreeSet<String>,
);
#[cfg(any(target_os = "macos", target_os = "linux", test))]
impl gpui::Global for Reservations {}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
impl Reservations {
    fn prune(&mut self, now: Instant) {
        let ended = &mut self.1;
        self.0.retain(|_, reservation| {
            let kept = reservation.until > now;
            if !kept {
                ended.extend(reservation.shared.lease.take());
            }
            kept
        });
    }

    fn remove(&mut self, name: &str) {
        if let Some(reservation) = self.0.remove(name) {
            self.1.extend(reservation.shared.lease);
        }
    }

    fn change(
        &mut self,
        caller: &Caller,
        name: &str,
        release: bool,
        now: Instant,
        can_start: crate::machine::Result<()>,
    ) -> Response {
        self.prune(now);
        let Some(owner) = owner(caller) else {
            return Response::error(ErrorCode::InvalidRequest, "Reserve from a pane or terminal");
        };
        // The broker ended that claim: only its owner still has to hear so.
        if self
            .0
            .get(name)
            .is_some_and(|lease| matches!(lease.shared.state, shared::State::Ended(_)))
        {
            self.remove(name);
        }
        if let Some(lease) = self.0.get(name)
            && lease.owner != owner
        {
            return Response::error(
                ErrorCode::Busy,
                format!("{name} is {}", lease.describe(now)),
            );
        }
        // Renewing an owned lease or releasing it needs no running slot.
        // Expired leases were pruned above and must pass admission again.
        if !release
            && !self.0.contains_key(name)
            && let Err(error) = can_start
        {
            return Response::error(ErrorCode::Busy, error.to_string());
        }
        if release {
            self.remove(name);
            Response::done(format!("Released {name}"))
        } else {
            // Bound even malformed clients; installed machine count is normally tiny.
            if self.0.len() >= 64 && !self.0.contains_key(name) {
                return Response::error(ErrorCode::Busy, "Too many machine reservations");
            }
            if let Some(held) = self.0.get_mut(name) {
                held.until = now + IDLE;
                if let Some(paused) = held.held_up(name) {
                    return paused;
                }
            } else {
                self.0.insert(
                    name.to_owned(),
                    Reservation {
                        owner,
                        until: now + IDLE,
                        shared: shared::Shared::default(),
                    },
                );
            }
            Response::done(format!(
                "Reserved {name} for this pane for 15 idle minutes; release when finished"
            ))
        }
    }

    fn check(&mut self, caller: &Caller, name: &str, now: Instant) -> Option<Response> {
        self.prune(now);
        let ended = |lease: &Reservation| matches!(lease.shared.state, shared::State::Ended(_));
        if self
            .0
            .get(name)
            .is_some_and(|lease| ended(lease) && owner(caller).as_ref() != Some(&lease.owner))
        {
            self.remove(name);
        }
        let lease = self.0.get_mut(name)?;
        if owner(caller).as_ref() != Some(&lease.owner) {
            return Some(Response::error(
                ErrorCode::Busy,
                format!("{name} is {}", lease.describe(now)),
            ));
        }
        // Guest commands take at most 600s, less than the idle lease.
        lease.until = now + IDLE;
        lease.held_up(name)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
impl Reservations {
    /// Like [`Self::check`], but refuses a caller holding no reservation
    /// too: MCP clients must reserve a machine before they drive it, so two
    /// never type into one screen.
    fn require(&mut self, caller: &Caller, name: &str, now: Instant) -> Option<Response> {
        self.prune(now);
        if !self.0.contains_key(name) {
            return Some(Response::error(
                ErrorCode::InvalidRequest,
                format!("Reserve {name} first, with machine_claim"),
            ));
        }
        self.check(caller, name, now)
    }
}

/// Whether `caller` must hold the machine's reservation to send it input or
/// run a command: MCP clients, whose sessions own reservations.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn must_hold(caller: &Caller) -> bool {
    matches!(caller.via, Some(Via::Mcp { .. }))
}

/// Whether `caller` currently holds an unexpired reservation on `name`.
#[cfg(all(feature = "mcp", any(target_os = "macos", target_os = "linux", test)))]
pub(super) fn holds(caller: &Caller, name: &str, cx: &App) -> bool {
    let Some(owner) = owner(caller) else {
        return false;
    };
    let Some(reservations) = cx.try_global::<Reservations>() else {
        return false;
    };
    let now = Instant::now();
    reservations.0.get(name).is_some_and(|lease| {
        lease.until > now
            && lease.owner == owner
            && !matches!(lease.shared.state, shared::State::Ended(_))
    })
}

#[cfg(all(
    feature = "mcp",
    not(any(target_os = "macos", target_os = "linux", test))
))]
pub(super) fn holds(_: &Caller, _: &str, _: &App) -> bool {
    false
}

#[cfg(all(test, feature = "mcp"))]
pub(super) fn seed_for_test(caller: &Caller, name: &str, cx: &mut App) {
    let response =
        cx.default_global::<Reservations>()
            .change(caller, name, false, Instant::now(), Ok(()));
    assert!(matches!(response, Response::Done { .. }), "{response:?}");
}

/// Active remote virtual machine reservations held by local MCP sessions,
/// keyed by `(endpoint_id, machine_name)`. Enforces that an MCP client claims
/// a borrowed machine (triggering the borrow prompt unless always allowed)
/// before driving it, and lets the session release its remote claim after
/// switches are turned off.
struct RemoteReservation {
    session: String,
    #[cfg(feature = "mcp")]
    requested_host: String,
    until: Instant,
}

#[derive(Default)]
struct RemoteReservations(BTreeMap<(String, String), RemoteReservation>);
impl gpui::Global for RemoteReservations {}

impl RemoteReservations {
    fn prune(&mut self, now: Instant) {
        self.0.retain(|_, lease| lease.until > now);
    }

    fn record(
        &mut self,
        session: &str,
        endpoint_id: &str,
        #[cfg_attr(not(feature = "mcp"), allow(unused_variables))] requested_host: &str,
        name: &str,
        dispatched_at: Instant,
        now: Instant,
    ) {
        self.prune(now);
        let until = dispatched_at + IDLE;
        if until <= now {
            return;
        }
        let key = (endpoint_id.to_owned(), name.to_owned());
        if self.0.len() >= 64 && !self.0.contains_key(&key) {
            return;
        }
        self.0.insert(
            key,
            RemoteReservation {
                session: session.to_owned(),
                #[cfg(feature = "mcp")]
                requested_host: requested_host.to_owned(),
                until,
            },
        );
    }

    fn renew(
        &mut self,
        session: &str,
        endpoint_id: &str,
        name: &str,
        dispatched_at: Instant,
        now: Instant,
    ) {
        let key = (endpoint_id.to_owned(), name.to_owned());
        if let Some(lease) = self.0.get_mut(&key)
            && lease.session == session
            && lease.until > dispatched_at
        {
            // Align local expiry with when the request was dispatched to the
            // lender (which renews its lease on arrival), never adding IDLE at
            // completion time after a long `machine_exec` or `machine_wait`.
            lease.until = lease.until.max(dispatched_at + IDLE);
        }
        self.prune(now);
    }

    fn release(&mut self, session: &str, endpoint_id: &str, name: &str, now: Instant) {
        self.prune(now);
        let key = (endpoint_id.to_owned(), name.to_owned());
        if self
            .0
            .get(&key)
            .is_some_and(|lease| lease.session == session)
        {
            self.0.remove(&key);
        }
    }

    fn require(
        &mut self,
        caller: &Caller,
        endpoint_id: &str,
        host_label: &str,
        name: &str,
        now: Instant,
    ) -> Option<Response> {
        let Some(Via::Mcp { session, .. }) = &caller.via else {
            return None;
        };
        self.prune(now);
        let Some(session) = session.as_deref() else {
            return Some(Response::error(
                ErrorCode::InvalidRequest,
                format!("Reserve {name} on {host_label} first, with machine_claim"),
            ));
        };
        let key = (endpoint_id.to_owned(), name.to_owned());
        match self.0.get_mut(&key) {
            Some(lease) if lease.session == session => {
                lease.until = now + IDLE;
                None
            }
            Some(lease) => Some(Response::error(
                ErrorCode::Busy,
                format!(
                    "{name} on {host_label} is busy: reserved by an MCP client ({}s remaining)",
                    lease.until.saturating_duration_since(now).as_secs()
                ),
            )),
            None => Some(Response::error(
                ErrorCode::InvalidRequest,
                format!("Reserve {name} on {host_label} first, with machine_claim"),
            )),
        }
    }

    #[cfg(feature = "mcp")]
    fn holds(
        &self,
        session: &str,
        host: &str,
        resolved_endpoint: Option<&str>,
        name: &str,
        now: Instant,
    ) -> bool {
        self.0.iter().any(|((endpoint_id, machine), lease)| {
            machine == name
                && lease.until > now
                && lease.session == session
                && (resolved_endpoint == Some(endpoint_id.as_str())
                    || lease.requested_host.eq_ignore_ascii_case(host)
                    || endpoint_id == host)
        })
    }
}

pub(super) fn record_remote(
    caller: &Caller,
    endpoint_id: &str,
    requested_host: &str,
    name: &str,
    dispatched_at: Instant,
    cx: &mut App,
) {
    let Some(Via::Mcp {
        session: Some(session),
        ..
    }) = &caller.via
    else {
        return;
    };
    cx.default_global::<RemoteReservations>().record(
        session,
        endpoint_id,
        requested_host,
        name,
        dispatched_at,
        Instant::now(),
    );
}

pub(super) fn release_remote(caller: &Caller, endpoint_id: &str, name: &str, cx: &mut App) {
    let Some(Via::Mcp {
        session: Some(session),
        ..
    }) = &caller.via
    else {
        return;
    };
    cx.default_global::<RemoteReservations>()
        .release(session, endpoint_id, name, Instant::now());
}

/// Renews an existing remote reservation owned by `caller` after a successful
/// remote operation (including reads such as `screenshot`, `agent`, or `wait`)
/// that renewed the reservation on the lending host. Does nothing if `caller`
/// does not already hold an unexpired reservation.
pub(super) fn renew_remote(
    caller: &Caller,
    endpoint_id: &str,
    name: &str,
    started_at: Instant,
    cx: &mut App,
) {
    let Some(Via::Mcp {
        session: Some(session),
        ..
    }) = &caller.via
    else {
        return;
    };
    if cx.try_global::<RemoteReservations>().is_none() {
        return;
    }
    cx.default_global::<RemoteReservations>().renew(
        session,
        endpoint_id,
        name,
        started_at,
        Instant::now(),
    );
}

pub(super) fn require_remote(
    caller: &Caller,
    endpoint_id: &str,
    host_label: &str,
    name: &str,
    cx: &mut App,
) -> Option<Response> {
    if !matches!(caller.via, Some(Via::Mcp { .. })) {
        return None;
    }
    cx.default_global::<RemoteReservations>().require(
        caller,
        endpoint_id,
        host_label,
        name,
        Instant::now(),
    )
}

#[cfg(feature = "mcp")]
pub(super) fn holds_remote(
    caller: &Caller,
    host: &str,
    resolved_endpoint: Option<&str>,
    name: &str,
    cx: &App,
) -> bool {
    let Some(Via::Mcp {
        session: Some(session),
        ..
    }) = &caller.via
    else {
        return false;
    };
    let Some(reservations) = cx.try_global::<RemoteReservations>() else {
        return false;
    };
    reservations.holds(session, host, resolved_endpoint, name, Instant::now())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn require(caller: &Caller, name: &str, cx: &mut App) -> Option<Response> {
    cx.default_global::<Reservations>()
        .require(caller, name, Instant::now())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn check(caller: &Caller, name: &str, cx: &mut App) -> Option<Response> {
    cx.default_global::<Reservations>()
        .check(caller, name, Instant::now())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn describe(name: &str, cx: &mut App) -> Option<String> {
    let now = Instant::now();
    let reservations = cx.default_global::<Reservations>();
    reservations.prune(now);
    reservations
        .0
        .get(name)
        .filter(|lease| !matches!(lease.shared.state, shared::State::Ended(_)))
        .map(|lease| lease.describe(now))
}

#[cfg(test)]
mod tests;
