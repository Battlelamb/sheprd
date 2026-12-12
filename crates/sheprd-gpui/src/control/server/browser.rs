//! Browser tabs, page notes, and the agents waiting for them.
use super::super::{
    Opening, Placed, Placement, Target, main_windows, plain, plain_path,
    protocol::{
        BrowserOpen, Caller, ErrorCode, FeedbackRequest, MAX_WAIT_SECONDS, NotesRequest, NotesTo,
        OpenedIn, Page, Response,
    },
    socket, valid_caller,
};
use crate::browser::{Feedback, FeedbackKey, LocalFile, Location, Scope, WebUrl};
use gpui::App;
use std::path::Path;

fn location(page: &Page) -> Result<Location, Response> {
    match page {
        Page::Url(url) => WebUrl::try_from(url.as_str())
            .map(|url| Location::Web { url })
            .map_err(|error| Response::error(ErrorCode::InvalidUrl, error.to_string())),
        Page::File(path) => {
            let home = crate::config::home().ok();
            LocalFile::new(Path::new(path), home.as_deref())
                .map(|file| Location::Local { file })
                .map_err(|error| Response::error(ErrorCode::InvalidUrl, error.to_string()))
        }
    }
}

/// Opens the page where the person is: in a window here, or, when they
/// last used a window on another computer showing the caller's terminal,
/// there (`forward`).
pub(super) fn open(request: &BrowserOpen, incoming: socket::Incoming, cx: &mut App) {
    let forward = valid_caller(&request.caller)
        .then(|| forward::open_target(&request.caller, cx))
        .flatten();
    let address = match (forward.is_some(), location(&request.page)) {
        (true, Ok(Location::Web { url })) => Some(url.as_str().to_owned()),
        // A path on a POSIX host names the same file to every window there.
        (true, Ok(Location::Local { file })) if cfg!(unix) => file
            .path()
            .to_str()
            .map(crate::browser::host_file::HostFile::address),
        _ => None,
    };
    match (forward, address) {
        (Some(forward), Some(address)) => forward::send(
            forward,
            crate::remote_browser::Action::Open {
                address,
                focus: request.focus,
            },
            incoming,
            forward::opened(),
        ),
        _ => incoming.respond(open_browser(request, cx)),
    }
}

/// Reloads the caller's pages here and asks windows elsewhere that showed
/// its terminal to reload theirs.
pub(super) fn reload_everywhere(caller: &Caller, incoming: socket::Incoming, cx: &mut App) {
    let response = reload(caller, cx);
    let Response::Reloaded { tabs, .. } = response else {
        incoming.respond(response);
        return;
    };
    match forward::reload_target(caller, cx) {
        Some(forward) => forward::send(
            forward,
            crate::remote_browser::Action::Reload,
            incoming,
            Response::Reloaded {
                tabs,
                forwarded: true,
            },
        ),
        None => incoming.respond(response),
    }
}

pub(super) fn open_browser(request: &BrowserOpen, cx: &mut App) -> Response {
    if !valid_caller(&request.caller) {
        return Response::error(
            ErrorCode::InvalidRequest,
            "Invalid workspace, pane, or daemon",
        );
    }
    let location = match location(&request.page) {
        Ok(location) => location,
        Err(response) => return response,
    };
    if !crate::browser::embedded() {
        match &location {
            Location::Web { url } if request.focus => {
                cx.open_url(url.as_str());
                return Response::Opened {
                    opened_in: OpenedIn::SystemBrowser,
                    workspace_id: None,
                    placement: Placement::Tab,
                };
            }
            Location::Web { .. } => {}
            Location::Local { file } => {
                return open_local_in_system_browser(file, &request.caller, cx);
            }
            _ => {
                return Response::error(
                    ErrorCode::Unsupported,
                    "Local pages need browser tabs, which this platform's build does not have",
                );
            }
        }
    }
    let mut windows = main_windows(cx);
    if windows.is_empty() {
        return Response::error(ErrorCode::NoWindow, "Sheprd has no window open");
    }
    if let Some(id) = request.caller.window {
        windows.retain(|handle| handle.window_id().as_u64() == id);
        if windows.is_empty() {
            return Response::error(ErrorCode::NotFound, format!("Sheprd has no window {id}"));
        }
    }
    let caller = &request.caller;
    holders_first(&mut windows, caller.terminal_id.as_deref(), cx);
    let target = super::target(caller);
    // First the window connected to the caller's own daemon; then, when the
    // socket paths are spelled differently, any window showing its workspace.
    for strict in [true, false] {
        for handle in &windows {
            let opening = Opening {
                location: &location,
                focus: request.focus,
                placement: request.placement,
            };
            let placed = handle.update(cx, |view, window, cx| {
                view.open_requested_browser_tab(&target, strict, &opening, window, cx)
            });
            match placed {
                Ok(Some(Placed::Opened {
                    workspace_id,
                    placement,
                })) => {
                    return Response::Opened {
                        opened_in: OpenedIn::Tab,
                        workspace_id: Some(workspace_id),
                        placement,
                    };
                }
                Ok(Some(Placed::Full)) => {
                    return Response::error(ErrorCode::TabLimit, "Too many browser tabs are open");
                }
                Ok(None) | Err(_) => {}
            }
        }
    }
    Response::error(
        ErrorCode::WorkspaceNotFound,
        match &caller.workspace_id {
            Some(id) => format!("No Sheprd window shows workspace {id}"),
            None => "No Sheprd window shows a workspace".into(),
        },
    )
}

/// Serves `file` over loopback HTTP and opens its token-scoped URL in the
/// system browser when this build has no embedded web views.
#[cfg(not(any(target_os = "macos", windows)))]
fn open_local_in_system_browser(file: &LocalFile, caller: &Caller, cx: &mut App) -> Response {
    let recipient = local_page_recipient(caller, cx);
    let page = crate::browser::loopback::ServedPage {
        file: file.clone(),
        recipient,
        daemon: caller
            .daemon_socket
            .as_deref()
            .map(std::path::PathBuf::from),
        window: caller.window,
    };
    let theme = current_theme(cx);
    let url = {
        let loopback = cx.default_global::<crate::browser::loopback::Loopback>();
        if let Some(theme) = &theme {
            loopback.set_theme(theme);
        }
        match loopback.register(page) {
            Ok(url) => url,
            Err(error) => {
                return Response::error(
                    ErrorCode::Failed,
                    format!("Could not start local page server: {error}"),
                );
            }
        }
    };
    cx.open_url(&url);
    Response::Opened {
        opened_in: OpenedIn::SystemBrowser,
        workspace_id: None,
        placement: Placement::Tab,
    }
}

#[cfg(any(target_os = "macos", windows))]
fn open_local_in_system_browser(_: &LocalFile, _: &Caller, _: &mut App) -> Response {
    Response::error(
        ErrorCode::Unsupported,
        "Local pages need browser tabs, which this platform's build does not have",
    )
}

#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn local_page_recipient(caller: &Caller, cx: &App) -> Option<FeedbackKey> {
    let pane = crate::control::origin(caller.pane_id.as_deref(), caller.terminal_id.as_deref())?;
    let core = core_scope_in(&pane, caller.window, cx);
    if pane.starts_with("core@") {
        return core.map(|scope| FeedbackKey {
            scope,
            pane_id: pane.into_owned(),
        });
    }
    let scope = core
        .or_else(|| {
            caller
                .daemon_socket
                .as_deref()
                .map(|daemon| Scope::local(Path::new(daemon)))
        })
        .or_else(|| {
            let target = super::target(caller);
            main_windows(cx)
                .into_iter()
                .filter(|handle| {
                    caller
                        .window
                        .is_none_or(|id| handle.window_id().as_u64() == id)
                })
                .find_map(|handle| {
                    handle
                        .read_with(cx, |view, _| {
                            view.control_target(&target, true)
                                .or_else(|| view.control_target(&target, false))
                                .map(|(index, _)| crate::browser::scope(&view.endpoints[index]))
                        })
                        .ok()
                        .flatten()
                })
        })
        .or_else(|| {
            sheprd_client::ConnectTarget::Local
                .socket_path()
                .ok()
                .map(|path| Scope::local(&path))
        })?;
    Some(FeedbackKey {
        scope,
        pane_id: pane.into_owned(),
    })
}

#[cfg(not(any(target_os = "macos", windows)))]
fn current_theme(cx: &App) -> Option<crate::config::Theme> {
    main_windows(cx)
        .into_iter()
        .find_map(|handle| handle.read_with(cx, |view, _| view.theme.clone()).ok())
        .or_else(|| {
            cx.try_global::<crate::app::InitialAppearance>()
                .map(|appearance| appearance.theme.clone())
        })
}

/// Puts the windows holding the caller's herdr-core `terminal` first, keeping
/// the frontmost order otherwise: several windows may show the workspace of
/// a terminal in a Herdr workspace, and only the one holding its tab can
/// place a page beside it.
pub(super) fn holders_first(
    windows: &mut [crate::window::main_window::MainWindow],
    terminal: Option<&str>,
    cx: &App,
) {
    let Some(terminal) = terminal else {
        return;
    };
    windows.sort_by_cached_key(|handle| {
        !handle
            .read_with(cx, |view, _| view.holds_core_terminal(terminal))
            .unwrap_or(false)
    });
}

/// Reloads every page the calling pane opened, in every window.
pub(super) fn reload(caller: &Caller, cx: &mut App) -> Response {
    let pane = crate::control::origin(caller.pane_id.as_deref(), caller.terminal_id.as_deref());
    let Some(pane) = pane.filter(|pane| valid_caller(caller) && plain(pane, 256)) else {
        return Response::error(
            ErrorCode::InvalidRequest,
            "browser reload runs in the pane that opened the page",
        );
    };
    let tabs: Vec<_> = cx
        .try_global::<crate::browser::Store>()
        .map(|store| store.opened_by(&pane).map(|tab| tab.id).collect())
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    if tabs
        .iter()
        .any(|id| crate::browser::live::controlled(*id, cx))
    {
        return Response::error(ErrorCode::Busy, "A phone is controlling this tab");
    }
    for handle in main_windows(cx) {
        let _ = handle.update(cx, |view, _, _| view.reload_browser_tabs(&tabs));
    }
    Response::Reloaded {
        tabs: tabs.len(),
        forwarded: false,
    }
}

/// Notes are pasted into an agent's prompt, so they keep their line breaks
/// and lose every other control character: none can end the paste early.
fn pastable(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !crate::notifications::unsafe_char(*c))
        .collect()
}

/// Hands notes from outside a window to the agent in the caller's pane: the
/// window showing that pane delivers them as it does page notes, and with
/// none they are kept for `browser feedback`.
pub(super) fn notes(request: &NotesRequest, cx: &mut App) -> Response {
    let caller = &request.caller;
    let pane = crate::control::origin(caller.pane_id.as_deref(), caller.terminal_id.as_deref());
    let Some(pane) = pane.filter(|_| valid_caller(caller)) else {
        return Response::error(
            ErrorCode::InvalidRequest,
            "Notes are sent from the pane of the agent they are for",
        );
    };
    let Some(daemon) = caller.daemon_socket.as_deref() else {
        return Response::error(
            ErrorCode::InvalidRequest,
            "Notes require the caller's daemon socket",
        );
    };
    let windows: Vec<_> = main_windows(cx)
        .into_iter()
        .filter(|handle| {
            caller
                .window
                .is_none_or(|id| handle.window_id().as_u64() == id)
        })
        .collect();
    if caller.window.is_some() && windows.is_empty() {
        return Response::error(ErrorCode::NotFound, "The requested window is not open");
    }
    let core = core_scope_in(&pane, caller.window, cx);
    if pane.starts_with("core@") && core.is_none() {
        return Response::error(
            ErrorCode::NotFound,
            "The remote core caller is not shown in a driving tab",
        );
    }
    let recipient = FeedbackKey {
        scope: core.unwrap_or_else(|| Scope::local(Path::new(daemon))),
        pane_id: pane.clone().into_owned(),
    };
    let text = pastable(&request.text);
    if text.trim().is_empty() {
        return Response::error(ErrorCode::InvalidRequest, "There are no notes to send");
    }
    // One take hands out at most this much, so a larger batch could never
    // be fetched.
    if crate::browser::json_size(&text) > crate::browser::TAKE_BUDGET {
        return Response::error(
            ErrorCode::InvalidRequest,
            "These notes are too long to send",
        );
    }
    let target = Target {
        daemon: caller.daemon_socket.as_deref().map(Path::new),
        workspace: None,
        pane: Some(&pane),
        terminal: None,
    };
    for handle in windows {
        let taken = handle.update(cx, |view, _, cx| {
            view.deliver_requested_notes(&target, &text, cx)
        });
        if let Ok(Some(to)) = taken {
            return Response::NotesSent { to };
        }
    }
    let feedback = cx.default_global::<Feedback>();
    let to = if feedback.is_waiting(&recipient) {
        NotesTo::Agent
    } else {
        NotesTo::Kept
    };
    feedback.keep(
        crate::browser::Batch {
            target: recipient,
            text,
        },
        None,
    );
    Response::NotesSent { to }
}

/// An agent waiting in `browser feedback --wait`.
pub(super) struct Waiter {
    target: FeedbackKey,
    until: std::time::Instant,
    incoming: socket::Incoming,
}

/// At most this many agents wait at once; the socket bounds connections too.
const MAX_WAITERS: usize = 8;

pub(super) fn feedback(
    request: &FeedbackRequest,
    incoming: socket::Incoming,
    waiters: &mut Vec<Waiter>,
    cx: &mut App,
) {
    if !plain(&request.pane_id, 256) {
        incoming.respond(Response::error(ErrorCode::InvalidRequest, "Invalid pane"));
        return;
    }
    let Some(daemon) = request
        .daemon_socket
        .as_deref()
        .filter(|path| plain_path(path))
    else {
        incoming.respond(Response::error(
            ErrorCode::InvalidRequest,
            "Feedback requires the caller's daemon socket",
        ));
        return;
    };
    // A herdr-core terminal's notes are kept under the daemon of the tab
    // holding it, where its pages opened, which need not be the session
    // whose socket the terminal inherited.
    let core = core_scope(&request.pane_id, cx);
    if request.pane_id.starts_with("core@") && core.is_none() {
        incoming.respond(Response::error(
            ErrorCode::NotFound,
            "The remote core caller is not shown in a driving tab",
        ));
        return;
    }
    let scope = core.unwrap_or_else(|| Scope::local(Path::new(daemon)));
    let target = FeedbackKey {
        scope,
        pane_id: request.pane_id.clone(),
    };
    let kept = take_feedback(&target, cx);
    if kept.is_some() || request.wait_seconds == 0 {
        respond_feedback(incoming, target, kept, cx);
        return;
    }
    if waiters.len() >= MAX_WAITERS {
        incoming.respond(Response::error(
            ErrorCode::Busy,
            "Too many agents are waiting for notes",
        ));
        return;
    }
    // A newer wait from the same pane replaces the older one.
    if let Some(index) = waiters.iter().position(|waiter| waiter.target == target) {
        waiters
            .remove(index)
            .incoming
            .respond(Response::Feedback { text: None });
    }
    waiters.push(Waiter {
        target,
        until: std::time::Instant::now()
            + std::time::Duration::from_secs(request.wait_seconds.min(MAX_WAIT_SECONDS)),
        incoming,
    });
}

/// The daemon whose tab holds the herdr-core terminal `pane_id` names, as
/// browser tabs name it, in the first window holding it.
pub(super) fn core_scope(pane_id: &str, cx: &App) -> Option<Scope> {
    core_scope_in(pane_id, None, cx)
}

fn core_scope_in(pane_id: &str, window: Option<u64>, cx: &App) -> Option<Scope> {
    main_windows(cx)
        .into_iter()
        .filter(|handle| window.is_none_or(|id| handle.window_id().as_u64() == id))
        .find_map(|handle| {
            handle
                .read_with(cx, |view, _| view.core_pane_scope(pane_id))
                .ok()
                .flatten()
        })
}

/// Takes what is kept for `target`. A tab shows its batch as kept until an
/// agent collects it, so the windows redraw once one does.
fn take_feedback(target: &FeedbackKey, cx: &mut App) -> Option<String> {
    let text = cx.default_global::<Feedback>().take(target);
    if text.is_some() {
        cx.refresh_windows();
    }
    text
}

fn respond_feedback(
    incoming: socket::Incoming,
    target: FeedbackKey,
    text: Option<String>,
    cx: &mut App,
) {
    if let Err(Response::Feedback { text: Some(text) }) =
        incoming.try_respond(Response::Feedback { text })
    {
        // Back first in line: it was the oldest when it was taken.
        cx.default_global::<Feedback>()
            .keep_again(crate::browser::Batch { target, text });
    }
}

/// Hands sent notes to waiting agents and releases the ones whose wait ran
/// out, then tells the windows who is still waiting.
pub(super) fn serve_waiters(waiters: &mut Vec<Waiter>, cx: &mut App) {
    let now = std::time::Instant::now();
    let mut still = Vec::with_capacity(waiters.len());
    for waiter in waiters.drain(..) {
        if !waiter.incoming.is_live() {
            continue;
        }
        let has = cx
            .try_global::<Feedback>()
            .is_some_and(|feedback| feedback.has(&waiter.target));
        if has {
            let text = take_feedback(&waiter.target, cx);
            respond_feedback(waiter.incoming, waiter.target, text, cx);
        } else if now >= waiter.until {
            waiter.incoming.respond(Response::Feedback { text: None });
        } else {
            still.push(waiter);
        }
    }
    *waiters = still;
    let panes: Vec<FeedbackKey> = waiters.iter().map(|waiter| waiter.target.clone()).collect();
    let current = cx.try_global::<Feedback>().map(Feedback::waiting);
    if current.is_none_or(|current| current != panes.as_slice()) {
        cx.default_global::<Feedback>().set_waiting(panes);
    }
}

mod forward;

#[cfg(test)]
mod tests;
