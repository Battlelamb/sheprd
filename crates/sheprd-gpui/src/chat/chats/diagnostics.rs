//! Explain attachment decisions once per change, including panes that never
//! make it into the bounded set and therefore never produce a link error.
//! Each line says how long the focused pane has waited since focus reached
//! it, so `native_chat_available` records how long switching to a chat took.

use super::{ChatPane, Chats};
use crate::chat::{Error, MAX_CHATS, Route, Target};
use sheprd_chat_protocol::TOKEN;
use sheprd_client::protocol::ClientShellSnapshot;
use std::time::Instant;

/// Slow-frame threshold above which even incremental `sync_view` calls log.
const SLOW_SYNC_MS: u64 = 20;

/// Whether `target` (or, before tracking, `route`) uses the host's chat
/// multiplexer; observed existing agents dial directly over SSH instead.
fn uses_multiplexer(target: Option<&Target>, route: Option<&Route>) -> bool {
    let route_multiplexed = target
        .map(|target| &target.route)
        .or(route)
        .is_some_and(Route::multiplexed);
    target_uses_multiplexer(target, route_multiplexed)
}

fn target_uses_multiplexer(target: Option<&Target>, route_multiplexed: bool) -> bool {
    match target {
        Some(target) => target.rides_multiplexer(route_multiplexed),
        None => route_multiplexed,
    }
}

pub(super) fn connecting(pane: &ChatPane, resumes: bool, order: usize, total: usize) {
    tracing::debug!(
        pane = %pane.target.pane_id,
        transport = pane.target.route.transport_label(),
        multiplexed = uses_multiplexer(Some(&pane.target), None),
        existing = pane.target.existing.is_some(),
        attempt = pane.generation,
        resumes,
        available = pane.available(),
        order,
        total,
        "Chat connecting"
    );
}

/// Joins every `#[source]` in `error`'s chain so protocol read/connect logs
/// record the underlying JSON or I/O cause rather than only the wrapper text.
fn error_cause(error: &dyn std::error::Error) -> Option<String> {
    let mut source = error.source()?;
    let mut chain = source.to_string();
    while let Some(next) = source.source() {
        chain.push_str(": ");
        chain.push_str(&next.to_string());
        source = next;
    }
    Some(chain)
}

pub(super) fn ended(pane: &ChatPane, error: &Error, before_live_ms: Option<u64>) {
    let cause = error_cause(error);
    tracing::debug!(
        %error,
        cause = cause.as_deref(),
        pane = %pane.target.pane_id,
        transport = pane.target.route.transport_label(),
        welcomed = pane.session.welcomed(),
        had_transcript = pane.session.synced(),
        before_live_ms,
        "Chat connection ended"
    );
}

pub(super) fn live(pane: &ChatPane, connect_ms: u64, snapshot: bool, shown: bool) {
    tracing::info!(
        pane = %pane.target.pane_id,
        transport = pane.target.route.transport_label(),
        multiplexed = uses_multiplexer(Some(&pane.target), None),
        attempt = pane.generation,
        connect_ms,
        snapshot,
        entries = pane.session.transcript().entries.len(),
        shown,
        "Chat connection live"
    );
}

pub(super) fn view_synced(pane: &ChatPane, history: bool, sync_ms: u64, text_ms: u64) {
    if !history && sync_ms < SLOW_SYNC_MS {
        return;
    }
    tracing::info!(
        pane = %pane.target.pane_id,
        transport = pane.target.route.transport_label(),
        history,
        entries = pane.session.transcript().entries.len(),
        sync_ms,
        text_ms,
        "Chat view synced"
    );
}

pub(super) fn dropped(
    dropped: usize,
    remote_dropped: usize,
    rested: usize,
    kept: usize,
    targets: usize,
    known: usize,
) {
    if dropped == 0 {
        return;
    }
    tracing::info!(
        dropped,
        remote_dropped,
        rested,
        kept,
        targets,
        known,
        "Chats dropped on reconcile"
    );
}

pub(super) struct Decision {
    host_index: usize,
    pane: String,
    reason: &'static str,
    /// When focus reached the pane.
    since: Instant,
    transport: &'static str,
}

impl Route {
    pub(super) fn transport_label(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Ssh(host) if sheprd_client::relay_host::is_relay_target(host) => "relay_ssh",
            Self::Ssh(_) => "ssh",
            Self::Remote(_) => "remote_connector",
        }
    }
}

impl Chats {
    /// Logs why `focused`, a core tab's pane or the daemon's, does or does
    /// not show its chat, when that changed.
    pub(in crate::chat) fn log_focused_attachment(
        &mut self,
        focused: Option<&str>,
        known: &[Target],
        snapshot: Option<&ClientShellSnapshot>,
        host_index: usize,
        enabled: bool,
        route: Option<&Route>,
    ) {
        let Some(pane) = focused else {
            self.diagnostic = None;
            return;
        };
        let core = pane.starts_with("core");
        // A core tab's chat has the route of its own host.
        let target = self
            .pane(pane)
            .map(|chat| &chat.target)
            .or_else(|| known.iter().find(|target| target.pane_id == pane));
        let route = target
            .map(|target| &target.route)
            .or(route.filter(|_| !core));
        let reason = if !enabled {
            "acp_chats_disabled"
        } else if route.is_none() && !core {
            "no_chat_route"
        } else if let Some(chat) = self.pane(pane) {
            if chat.available() {
                if self.raw.contains(&chat.target) {
                    "terminal_selected"
                } else {
                    "native_chat_available"
                }
            } else if chat.permanent {
                "attachment_stopped"
            } else if chat.retry_at.is_some() {
                "attachment_retry_pending"
            } else {
                "awaiting_transcript"
            }
        } else {
            untracked_reason(snapshot, pane, known)
        };
        let transport = route.map_or("none", Route::transport_label);
        let last = self.diagnostic.as_ref();
        let since = last
            .filter(|last| last.host_index == host_index && last.pane == pane)
            .map_or_else(Instant::now, |last| last.since);
        if last.is_some_and(|last| {
            last.host_index == host_index
                && last.pane == pane
                && last.reason == reason
                && last.transport == transport
        }) {
            return;
        }
        tracing::info!(
            pane,
            host_index,
            reason,
            transport,
            multiplexed = uses_multiplexer(target, route),
            existing = target.is_some_and(|target| target.existing.is_some()),
            waited_ms = crate::chat::millis_since(since),
            targets = self.panes.len(),
            resting = self.resting.len(),
            limit = route.map_or(MAX_CHATS, Route::max_chats),
            "Focused pane chat attachment"
        );
        self.diagnostic = Some(Decision {
            host_index,
            pane: pane.to_owned(),
            reason,
            since,
            transport,
        });
    }
}

/// Why `pane` has no chat attached. A known target without an attached pane
/// was excluded by the window's bound.
fn untracked_reason(
    snapshot: Option<&ClientShellSnapshot>,
    pane: &str,
    known: &[Target],
) -> &'static str {
    if known.iter().any(|target| target.pane_id == pane) {
        return "chat_limit_reached";
    }
    if pane.starts_with("core") {
        return "no_core_chat";
    }
    let Some(snapshot) = snapshot else {
        return "no_agent_report";
    };
    let mut reason = "no_agent_report";
    for agent in snapshot.agents.iter().filter(|agent| agent.pane_id == pane) {
        if agent.tokens.iter().any(|(name, _)| name == TOKEN) {
            reason = "invalid_acp_endpoint";
        } else if reason == "no_agent_report" {
            reason = "no_acp_endpoint";
        }
    }
    reason
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::discovery;

    #[test]
    fn observed_existing_agents_are_not_reported_as_multiplexed() {
        let mut target = Target {
            endpoint: sheprd_chat_protocol::EndpointId::random(),
            existing: None,
            pane_id: "p1".into(),
            route: Route::Ssh("user@studio".into()),
            surface: crate::chat::Surface::Herdr,
        };
        assert!(target_uses_multiplexer(Some(&target), true));
        assert!(!target_uses_multiplexer(Some(&target), false));

        target.existing = Some(crate::chat::existing::Binding {
            pane_id: "p1".into(),
            agent: sheprd_chat_protocol::Agent::Claude,
            session_id: "01234567-89ab-cdef-0123-456789abcdef".into(),
            herdr_session: None,
            pid: 42,
            shell_pid: 41,
            started_ticks: 100,
        });
        assert!(!target_uses_multiplexer(Some(&target), true));
        assert!(target_uses_multiplexer(None, true));
    }

    #[test]
    fn paired_ssh_routes_have_a_distinct_transport_label() {
        let relay = sheprd_client::relay_host::host_name("0123456789abcdef");
        assert_eq!(
            Route::Ssh(format!("user@{relay}")).transport_label(),
            "relay_ssh"
        );
        assert_eq!(Route::Ssh("user@studio".into()).transport_label(), "ssh");
        assert_eq!(Route::Local.transport_label(), "local");
    }

    #[test]
    fn excluded_acp_pane_is_distinguished_from_missing_metadata() {
        let mut snapshot = crate::sidebar::layout_tests::snapshot(1);
        let template = snapshot.agents[0].clone();
        snapshot.agents = (0..=MAX_CHATS)
            .map(|n| {
                let mut agent = template.clone();
                agent.pane_id = format!("p{n}");
                agent.tokens = vec![(TOKEN.into(), "0".repeat(32))];
                agent
            })
            .collect();
        let excluded = format!("p{MAX_CHATS}");
        let known = discovery::targets(&snapshot, Some(&Route::Local));
        let targets = discovery::bounded(known.clone(), |_| 2);
        assert!(targets.iter().all(|target| target.pane_id != excluded));
        assert_eq!(
            untracked_reason(Some(&snapshot), &excluded, &known),
            "chat_limit_reached"
        );

        let visible = discovery::bounded(known, |pane| u8::from(pane != excluded));
        assert!(visible.iter().any(|target| target.pane_id == excluded));

        snapshot.agents[MAX_CHATS].tokens[0].1.clear();
        assert_eq!(
            untracked_reason(Some(&snapshot), &excluded, &[]),
            "invalid_acp_endpoint"
        );
        snapshot.agents[MAX_CHATS].tokens.clear();
        assert_eq!(
            untracked_reason(Some(&snapshot), &excluded, &[]),
            "no_acp_endpoint"
        );
        assert_eq!(
            untracked_reason(Some(&snapshot), "absent", &[]),
            "no_agent_report"
        );
        assert_eq!(untracked_reason(None, "core:t1", &[]), "no_core_chat");
    }

    #[test]
    fn error_cause_flattens_nested_protocol_sources() {
        assert_eq!(error_cause(&Error::Closed), None);

        let connect = Error::Connect(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "refused",
        ));
        assert_eq!(error_cause(&connect).as_deref(), Some("refused"));

        let Err(json_err) =
            serde_json::from_str::<sheprd_chat_protocol::ServerMessage>("{not json}")
        else {
            panic!("invalid JSON should fail to deserialize");
        };
        let json_detail = json_err.to_string();
        let read_json = Error::Read(sheprd_chat_protocol::Error::Json(json_err));
        let Some(cause) = error_cause(&read_json) else {
            panic!("expected nested JSON source");
        };
        assert!(cause.contains("chat message is not valid JSON for this protocol"));
        assert!(cause.contains(&json_detail));

        let read_limit = Error::Read(sheprd_chat_protocol::Error::FrameLimit { len: 99 });
        assert_eq!(
            error_cause(&read_limit).as_deref(),
            Some("chat frame of 99 bytes exceeds the limit")
        );
    }
}
