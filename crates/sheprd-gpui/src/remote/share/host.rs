//! Delegating read-only session sharing to a remote host's own
//! `sheprd-remote-control` daemon over SSH (`sheprd-remote-control share`),
//! with automatic fallback to hosting the share through this computer's local
//! daemon when the remote host cannot host it.

use super::PreviewState;
use crate::{
    SheprdWindow,
    chat::{self, Route, Surface},
    teleport::Host,
};
use sheprd_chat_protocol::EndpointId;
use sheprd_client::{ConnectTarget, ScriptLimits};
use sheprd_remote_control::control::{
    ErrorCode,
    sharing::{HostRequest, HostResponse, ShareAttach, ShareSource, ShareSummary, ShareTransport},
};
use std::{collections::BTreeMap, sync::atomic::AtomicBool, time::Duration};

/// Maximum JSON answer read from `sheprd-remote-control share` on a host: a
/// preview may carry a link card of up to [`sheprd_relay::wire::MAX_CARD`]
/// PNG bytes in base64, plus the preview text and the rest of the answer.
const OUTPUT: u64 = (sheprd_relay::wire::MAX_CARD.div_ceil(3) * 4 + TEXT) as u64;
/// Room in [`OUTPUT`] for everything but the card's base64.
const TEXT: usize = 256 * 1024;
/// How long a remote host may stay silent while probing, previewing, or
/// connecting to a relay to create a share.
const IDLE: Duration = Duration::from_secs(25);

/// Finds the host's `sheprd-remote-control` without installing it and runs
/// `share` against its local daemon. Missing/older binaries or stopped daemons
/// print nothing, signalling fallback to the local daemon.
pub(crate) const SCRIPT: &str = concat!(
    crate::remote::program::find_program!(),
    "\
if [ -x \"$program\" ]; then \"$program\" share 2>/dev/null || true; fi
"
);

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("could not decode the remote host's sharing response")]
    Answer(#[source] serde_json::Error),
    #[error("could not run sheprd-remote-control share on the host: {0}")]
    Run(#[source] sheprd_client::Error),
    #[error("remote sharing delegation is not supported for this host")]
    Unsupported,
}

/// Runs one [`HostRequest`] against the remote host `target` reaches. Blocking.
pub(crate) type Run =
    fn(&ConnectTarget, &HostRequest, &AtomicBool) -> Result<Option<HostResponse>, Error>;

/// Runs `request` on the remote host's `sheprd-remote-control` daemon over its
/// authenticated transport; returns `Ok(None)` when the host has no compatible
/// daemon answering. Blocking.
pub(crate) fn run(
    target: &ConnectTarget,
    request: &HostRequest,
    cancelled: &AtomicBool,
) -> Result<Option<HostResponse>, Error> {
    let host = Host::new(target).map_err(|_| Error::Unsupported)?;
    let input = serde_json::to_vec(request).map_err(Error::Answer)?;
    let mut output = Vec::new();
    host.stream(
        SCRIPT,
        input.as_slice(),
        &mut output,
        ScriptLimits {
            output: OUTPUT,
            idle: IDLE,
        },
        cancelled,
    )
    .map_err(Error::Run)?;
    parse(&output)
}

pub(crate) fn parse(output: &[u8]) -> Result<Option<HostResponse>, Error> {
    if output.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(output)
        .map(Some)
        .map_err(Error::Answer)
}

/// Canonical pane key for tracking active shares in `Supervisor` and for
/// disambiguating fallback-hosted remote shares in this computer's daemon.
/// Local panes keep their raw pane ID unchanged.
pub(crate) fn pane_key(target: &chat::Target) -> String {
    match &target.route {
        Route::Local => target.pane_id.clone(),
        Route::Ssh(host) => format!("ssh:{host}/{}", target.pane_id),
        Route::Remote(ConnectTarget::Ssh {
            target: host,
            session,
        }) if !session.is_empty() => {
            format!("ssh:{host}:{session}/{}", target.pane_id)
        }
        Route::Remote(ConnectTarget::Ssh { target: host, .. }) => {
            format!("ssh:{host}/{}", target.pane_id)
        }
        Route::Remote(ConnectTarget::Wsl { distro, session }) if !session.is_empty() => {
            format!("wsl:{distro}:{session}/{}", target.pane_id)
        }
        Route::Remote(ConnectTarget::Wsl { distro, .. }) => {
            format!("wsl:{distro}/{}", target.pane_id)
        }
        #[cfg(feature = "cloud")]
        Route::Remote(ConnectTarget::Cloud { id, .. }) => {
            format!("cloud:{id}/{}", target.pane_id)
        }
        Route::Remote(_) => format!("remote/{}", target.pane_id),
    }
}

/// The pane identifier as the remote host's own `sheprd-remote-control` daemon
/// knows it.
pub(crate) fn remote_pane_id(target: &chat::Target) -> String {
    match &target.surface {
        Surface::Core(terminal) | Surface::RemoteCore { terminal, .. } => {
            format!("core:{terminal}")
        }
        Surface::Herdr => target.pane_id.clone(),
    }
}

/// Builds the local-daemon fallback [`ShareSource`] for a remote chat, when
/// this computer's daemon can attach to its transport directly.
pub(crate) fn fallback_source(target: &chat::Target) -> Option<ShareSource> {
    let transport = match &target.route {
        Route::Local => return None,
        Route::Ssh(host) => ShareTransport::Ssh {
            target: host.clone(),
        },
        Route::Remote(ConnectTarget::Ssh { target: host, .. }) => ShareTransport::Ssh {
            target: host.clone(),
        },
        Route::Remote(ConnectTarget::Wsl { distro, .. }) => ShareTransport::Wsl {
            distro: distro.clone(),
        },
        Route::Remote(_) => return None,
    };
    let attach = match &target.existing {
        Some(binding) => ShareAttach::Observe {
            agent: binding.agent.name().to_owned(),
            session_id: binding.session_id.clone(),
            pid: binding.pid,
            started_ticks: binding.started_ticks,
            pane: remote_pane_id(target),
        },
        None => ShareAttach::Connect {
            endpoint: target.endpoint.clone(),
        },
    };
    Some(ShareSource { transport, attach })
}

/// Resolved remote chat context for opening the Share dialog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RemoteTarget {
    pub(crate) host_name: String,
    pub(crate) connect: ConnectTarget,
    pub(crate) remote_pane: String,
    pub(crate) endpoint: EndpointId,
    pub(crate) share_key: String,
    pub(crate) fallback: Option<ShareSource>,
}

impl RemoteTarget {
    pub(crate) fn from_chat(
        target: &chat::Target,
        host_name: String,
        connect: ConnectTarget,
    ) -> Self {
        Self {
            host_name,
            connect,
            remote_pane: remote_pane_id(target),
            endpoint: target.endpoint.clone(),
            share_key: pane_key(target),
            fallback: fallback_source(target),
        }
    }
}

impl SheprdWindow {
    pub(super) fn remote_share_target(&self, target: &chat::Target) -> Option<RemoteTarget> {
        if target.is_local() {
            return None;
        }
        let endpoint = match &target.surface {
            Surface::RemoteCore {
                host: crate::core_terminals::Host::Remote(scope),
                ..
            } => self
                .endpoints
                .iter()
                .find(|endpoint| endpoint.id == scope.as_str()),
            _ => match &target.route {
                Route::Remote(connect) => self
                    .endpoints
                    .iter()
                    .find(|endpoint| endpoint.connection.target == *connect),
                Route::Ssh(ssh_target) => self
                    .endpoints
                    .get(self.selected_endpoint)
                    .filter(|endpoint| {
                        matches!(
                            &endpoint.connection.target,
                            ConnectTarget::Ssh { target, .. } if target == ssh_target
                        )
                    })
                    .or_else(|| {
                        self.endpoints.iter().find(|endpoint| {
                            matches!(
                                &endpoint.connection.target,
                                ConnectTarget::Ssh { target, .. } if target == ssh_target
                            )
                        })
                    }),
                Route::Local => return None,
            },
        };
        let host_name = endpoint
            .map(|endpoint| endpoint.label.clone())
            .or_else(|| target.route.remote_name().map(str::to_owned))
            .unwrap_or_else(|| "remote".to_owned());
        let connect = match &target.route {
            Route::Remote(connect) => connect.clone(),
            Route::Ssh(ssh_target) => endpoint
                .map(|endpoint| endpoint.connection.target.clone())
                .filter(|connect| matches!(connect, ConnectTarget::Ssh { .. }))
                .unwrap_or_else(|| ConnectTarget::Ssh {
                    target: ssh_target.clone(),
                    session: String::new(),
                }),
            Route::Local => return None,
        };
        Some(RemoteTarget::from_chat(target, host_name, connect))
    }
}

/// Outcome of probing the remote host for Option 2 delegation.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Delegation {
    UseHost {
        relays: Vec<String>,
        relay_static_max: BTreeMap<String, u32>,
        active: Vec<ShareSummary>,
        preview: PreviewState,
    },
    Fallback,
}

/// Decides whether to delegate sharing to the remote host (Option 2) or fall
/// back to hosting via this computer's local daemon (Option 1).
pub(crate) fn decide(answer: Result<Option<HostResponse>, Error>) -> Delegation {
    let Ok(Some(HostResponse::Probe {
        relays,
        relay_static_max,
        active,
        preview,
        preview_error,
    })) = answer
    else {
        return Delegation::Fallback;
    };
    let unresolvable = preview.is_none()
        && preview_error.as_ref().is_some_and(|error| {
            matches!(error.code, ErrorCode::UnknownChat | ErrorCode::Unsupported)
        });
    if (unresolvable || relays.is_empty()) && active.is_empty() {
        return Delegation::Fallback;
    }
    let preview = match (preview, preview_error) {
        (Some(preview), _) => PreviewState::Ready(preview),
        (None, Some(error)) => PreviewState::Failed(error.message),
        (None, None) => PreviewState::Failed(crate::remote::Error::Unexpected.to_string()),
    };
    Delegation::UseHost {
        relays,
        relay_static_max,
        active,
        preview,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sheprd_backend::TerminalId;
    use sheprd_remote_control::control::sharing::{HostError, SharePreview};

    #[test]
    fn pane_key_keeps_local_unchanged_and_scopes_remote() {
        let local = chat::Target {
            endpoint: EndpointId::random(),
            existing: None,
            pane_id: "w1:p1".into(),
            route: Route::Local,
            surface: Surface::Herdr,
        };
        assert_eq!(pane_key(&local), "w1:p1");

        let ssh = chat::Target {
            route: Route::Ssh("m4max".into()),
            ..local.clone()
        };
        assert_eq!(pane_key(&ssh), "ssh:m4max/w1:p1");
        assert_eq!(remote_pane_id(&ssh), "w1:p1");

        let named_session = chat::Target {
            route: Route::Remote(ConnectTarget::Ssh {
                target: "m4max".into(),
                session: "work".into(),
            }),
            ..local.clone()
        };
        assert_eq!(pane_key(&named_session), "ssh:m4max:work/w1:p1");

        let remote_core = chat::Target {
            pane_id: "core@9:ssh:m4max:t1".into(),
            route: Route::Ssh("m4max".into()),
            surface: Surface::RemoteCore {
                host: crate::core_terminals::Host::Local,
                terminal: TerminalId::new("t1").unwrap(),
            },
            ..local
        };
        assert_eq!(remote_pane_id(&remote_core), "core:t1");
    }

    #[test]
    fn output_limit_fits_largest_card_preview() {
        let card = sheprd_remote_control::control::sharing::CardImage {
            png: "A".repeat(sheprd_relay::wire::MAX_CARD.div_ceil(3) * 4),
            width: 1200,
            height: 630,
            token: "t".repeat(64),
        };
        let entries = (0..32)
            .map(|_| sheprd_remote_control::control::sharing::PreviewEntry {
                role: sheprd_remote_control::control::sharing::PreviewRole::Agent,
                text: "\u{1F600}".repeat(240),
            })
            .collect();
        let answer = HostResponse::Preview(SharePreview {
            entries,
            truncated: true,
            total_entries: 500,
            card: Some(card),
        });
        let json = serde_json::to_vec(&answer).unwrap();
        assert!(json.len() as u64 <= OUTPUT, "{} > {OUTPUT}", json.len());
    }

    #[test]
    fn decide_delegates_when_host_has_relay_and_preview() {
        let preview = SharePreview {
            entries: Vec::new(),
            truncated: false,
            total_entries: 0,
            card: None,
        };
        let decision = decide(Ok(Some(HostResponse::Probe {
            relays: vec!["https://relay.example.test".into()],
            relay_static_max: BTreeMap::from([("https://relay.example.test".into(), 3600)]),
            active: Vec::new(),
            preview: Some(preview.clone()),
            preview_error: None,
        })));
        assert_eq!(
            decision,
            Delegation::UseHost {
                relays: vec!["https://relay.example.test".into()],
                relay_static_max: BTreeMap::from([("https://relay.example.test".into(), 3600)]),
                active: Vec::new(),
                preview: PreviewState::Ready(preview),
            }
        );
    }

    #[test]
    fn decide_falls_back_when_host_unavailable_no_relays_or_unknown_chat() {
        assert_eq!(decide(Ok(None)), Delegation::Fallback);
        assert_eq!(decide(Err(Error::Unsupported)), Delegation::Fallback);
        assert_eq!(
            decide(Ok(Some(HostResponse::Probe {
                relays: Vec::new(),
                relay_static_max: BTreeMap::new(),
                active: Vec::new(),
                preview: Some(SharePreview {
                    entries: Vec::new(),
                    truncated: false,
                    total_entries: 0,
                    card: None,
                }),
                preview_error: None,
            }))),
            Delegation::Fallback
        );
        assert_eq!(
            decide(Ok(Some(HostResponse::Probe {
                relays: vec!["https://relay.example.test".into()],
                relay_static_max: BTreeMap::new(),
                active: Vec::new(),
                preview: None,
                preview_error: Some(HostError {
                    code: ErrorCode::UnknownChat,
                    message: "missing".into(),
                }),
            }))),
            Delegation::Fallback
        );
    }
}
