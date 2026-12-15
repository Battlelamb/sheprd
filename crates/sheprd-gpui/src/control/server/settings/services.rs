//! `update` and `integrations`: what the app's updater and the selected
//! host report. Nothing here downloads, installs, or runs an installer, save
//! `update install --confirmed`, which hands the update to the same steps a
//! paired phone's request takes (`crate::remote::Supervisor`).
use super::{
    super::{main_windows, window_for},
    Watches, socket,
};
use crate::window::main_window::MainWindow;
use crate::{
    SheprdWindow,
    control::protocol::{
        Caller, ErrorCode, Response,
        settings::{CliUpdateAgentInfo, IntegrationInfo, Reply},
    },
    updater::{State, Updater},
};
use gpui::App;
use std::time::Duration;

/// The state's short name, its detail, and the version it names. The
/// detail is English: the command line's words are not localized.
pub(super) fn describe(state: &State) -> (&'static str, Option<String>, Option<&str>) {
    match state {
        State::Disabled(reason) => ("disabled", Some(reason.to_string()), None),
        State::Idle => ("idle", None, None),
        State::Checking => ("checking", None, None),
        State::Current => ("current", None, None),
        State::Available { version, .. } => ("available", None, Some(version)),
        State::Downloading { .. } => ("downloading", None, None),
        State::Ready { version } => ("ready", None, Some(version)),
        State::Installing => ("installing", None, None),
        State::Homebrew { version, .. } => ("homebrew", None, Some(version)),
        State::Upgrading { detail } => ("upgrading", Some(detail.to_string()), None),
        State::Restart { version } => ("restart", None, Some(version)),
        State::Restarting => ("restarting", None, None),
        State::Cancelling => ("cancelling", None, None),
        State::Error(failure) => ("error", Some(failure.to_string()), None),
    }
}

fn reply(updater: &Updater) -> Response {
    let (state, detail, version) = describe(updater.state());
    Response::Settings {
        reply: Reply::Update {
            state: state.to_owned(),
            latest: version.or(updater.latest_version()).map(str::to_owned),
            current: Some(crate::APP_VERSION.to_owned()),
            detail,
        },
    }
}

/// The window that runs the app's updater: the only one whose updater is
/// not disabled, or else the first opened, whose reason is the real one.
fn updater_window(cx: &mut App) -> Option<MainWindow> {
    let mut windows = main_windows(cx);
    windows.sort_by_key(|handle| handle.window_id().as_u64());
    let running = windows
        .iter()
        .find(|handle| {
            handle
                .read_with(cx, |view, _| {
                    !matches!(view.updater.state(), State::Disabled(_))
                })
                .unwrap_or(false)
        })
        .cloned();
    running.or_else(|| windows.first().cloned())
}

fn no_window() -> Response {
    Response::error(ErrorCode::NoWindow, "Sheprd has no window open")
}

pub(super) fn update(cx: &mut App) -> Response {
    let Some(handle) = updater_window(cx) else {
        return no_window();
    };
    handle
        .read_with(cx, |view, _| reply(&view.updater))
        .unwrap_or_else(|_| no_window())
}

/// `update install`. Unconfirmed, it opens the App Updates window and
/// the user decides there. Confirmed, the user approved it in the Sheprd
/// that reached this machine over SSH, and the updater is stepped through
/// download, install, and restart. A caller in one of this app's panes or
/// terminals is an agent here, which must not approve the update itself.
pub(super) fn install_update(caller: &Caller, confirmed: bool, cx: &mut App) -> Response {
    let Some(handle) = updater_window(cx) else {
        return no_window();
    };
    let disabled = handle
        .read_with(cx, |view, _| match view.updater.state() {
            State::Disabled(reason) => Some(reason.to_string()),
            _ => None,
        })
        .unwrap_or(None);
    if let Some(reason) = disabled {
        return Response::error(
            ErrorCode::Unsupported,
            format!("Updates are off in this build: {reason}"),
        );
    }
    if !confirmed {
        return handle
            .update(cx, |view, window, cx| {
                if !view.request_update_confirmation(window, cx) {
                    return Response::error(
                        ErrorCode::WindowBusy,
                        "App Updates or another dialog is already open; close it first",
                    );
                }
                reply(&view.updater)
            })
            .unwrap_or_else(|_| no_window());
    }
    if caller.pane_id.is_some() || caller.terminal_id.is_some() {
        return Response::error(
            ErrorCode::Failed,
            "Only the Sheprd that connects to this machine can confirm its update; \
             run `sheprd update install` to ask here",
        );
    }
    if !crate::remote::Supervisor::request_update(cx) {
        return Response::error(
            ErrorCode::Unsupported,
            "This app does not take updates from elsewhere",
        );
    }
    handle
        .read_with(cx, |view, _| reply(&view.updater))
        .unwrap_or_else(|_| no_window())
}

pub(super) fn check_update(
    wait: Duration,
    incoming: socket::Incoming,
    watches: &mut Watches,
    cx: &mut App,
) {
    let Some(handle) = updater_window(cx) else {
        incoming.respond(no_window());
        return;
    };
    // Some refusal, or none once the check is asked for.
    let refused = handle.update(cx, |view, _, _| {
        if let State::Disabled(reason) = view.updater.state() {
            return Some(Response::error(
                ErrorCode::Unsupported,
                format!("Updates are off in this build: {reason}"),
            ));
        }
        // A busy updater, such as one downloading, keeps what it is doing.
        view.updater.check();
        None
    });
    match refused {
        Ok(None) => {}
        Ok(Some(response)) => {
            incoming.respond(response);
            return;
        }
        Err(_) => {
            incoming.respond(no_window());
            return;
        }
    }
    watches.add(
        incoming,
        wait,
        move |cx| match handle.read_with(cx, |view, _| {
            (!matches!(view.updater.state(), State::Checking)).then(|| reply(&view.updater))
        }) {
            Ok(answer) => answer,
            Err(_) => Some(no_window()),
        },
        Response::error(ErrorCode::Timeout, "No answer about the latest release yet"),
        cx,
    );
}

pub(super) fn integrations(
    caller: &Caller,
    wait: Duration,
    incoming: socket::Incoming,
    watches: &mut Watches,
    cx: &mut App,
) {
    let handle = match window_for(caller, cx) {
        Ok(handle) => handle,
        Err(response) => {
            incoming.respond(response);
            return;
        }
    };
    if handle
        .update(cx, |view, _, cx| view.load_integrations(cx))
        .is_err()
    {
        incoming.respond(no_window());
        return;
    }
    watches.add(
        incoming,
        wait,
        move |cx| match handle.read_with(cx, |view, _| listed(view)) {
            Ok(answer) => answer,
            Err(_) => Some(Response::error(ErrorCode::NoWindow, "The window closed")),
        },
        Response::error(
            ErrorCode::Timeout,
            "The host did not list its integrations in time",
        ),
        cx,
    );
}

fn listed(view: &SheprdWindow) -> Option<Response> {
    let integrations = &view.integrations;
    if integrations.busy {
        return None;
    }
    if let Some(error) = &integrations.error {
        return Some(Response::error(ErrorCode::Failed, error.clone()));
    }
    Some(Response::Settings {
        reply: Reply::Integrations {
            integrations: integrations
                .listed()
                .map(|(id, label, status)| IntegrationInfo {
                    id: id.to_owned(),
                    label: label.to_owned(),
                    status: status.to_owned(),
                })
                .collect(),
        },
    })
}

fn cli_updates_reply(cx: &App) -> Response {
    use crate::cli_updater::{CliUpdateStage, CliUpdater};
    let snapshot = CliUpdater::snapshot(cx);
    if !snapshot.installed {
        return Response::error(
            ErrorCode::Unsupported,
            "Agent CLI updates are not active in this instance",
        );
    }
    let agents = snapshot
        .entries
        .into_iter()
        .map(|(agent, entry)| {
            let state = entry.stage.name().to_owned();
            let (version, previous, method, detail) = match entry.stage {
                CliUpdateStage::Idle => (None, None, None, None),
                CliUpdateStage::Updating { step } => (None, None, None, Some(step)),
                CliUpdateStage::Updated {
                    previous,
                    current,
                    method,
                } => (current, previous, Some(method), None),
                CliUpdateStage::UpToDate { version, method } => (version, None, Some(method), None),
                CliUpdateStage::Skipped { reason } => (None, None, None, Some(reason)),
                CliUpdateStage::Failed { message } => (None, None, None, Some(message)),
            };
            CliUpdateAgentInfo {
                agent: agent.name().to_owned(),
                name: agent.display_name().to_owned(),
                state,
                version,
                previous,
                method,
                detail,
            }
        })
        .collect();
    Response::Settings {
        reply: Reply::CliUpdates {
            auto_update: snapshot.auto_update,
            running: snapshot.running,
            last_check_secs_ago: snapshot.last_check_secs_ago,
            agents,
        },
    }
}

pub(super) fn cli_updates(cx: &App) -> Response {
    cli_updates_reply(cx)
}

pub(super) fn run_cli_updates(caller: &Caller, agent: Option<&str>, cx: &mut App) -> Response {
    use crate::cli_updater::CliUpdater;
    // Refuse callers running inside an agent pane/terminal or relayed over MCP/Lend
    // so an agent cannot silently install or replace local CLI binaries without
    // the person at the machine.
    if caller.pane_id.is_some() || caller.terminal_id.is_some() || caller.via.is_some() {
        return Response::error(
            ErrorCode::Failed,
            "Agents and relays cannot start CLI updates; run `sheprd update clis run` \
             from your own shell or update from Settings > Chat > Agents",
        );
    }
    if !CliUpdater::snapshot(cx).installed {
        return Response::error(
            ErrorCode::Unsupported,
            "Agent CLI updates are not active in this instance",
        );
    }
    let started = match agent {
        Some(raw) => match raw.parse::<sheprd_chat_protocol::Agent>() {
            Ok(parsed) => CliUpdater::update_agent(parsed, cx),
            Err(_) => {
                return Response::error(
                    ErrorCode::InvalidRequest,
                    format!(
                        "Unknown agent `{raw}`; expected one of: {}",
                        sheprd_chat_protocol::Agent::names()
                    ),
                );
            }
        },
        None => CliUpdater::check_now(cx),
    };
    if !started {
        return Response::error(ErrorCode::Busy, "Agent CLI updates are already running");
    }
    cli_updates_reply(cx)
}
