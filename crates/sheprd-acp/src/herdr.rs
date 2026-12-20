//! Tells Herdr what the pane's agent is doing, how Sheprd can reach it,
//! and the prompt it was last sent, which titles the pane and names its tab.
//!
//! Reports go through Herdr's JSON API on a worker thread from a mailbox that
//! keeps only the latest standing and prompt, so a slow daemon never holds up
//! the chat.

mod core;
pub(crate) mod naming;
#[cfg(feature = "tmux")]
mod tmux;

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

use sheprd_chat_protocol::Standing;
use sheprd_client::protocol::AgentStatus;

use crate::{Error, Result};

/// The report source, so Herdr can tell these reports from its own detection.
const SOURCE: &str = "herdr-acp";
/// The agent label Herdr records for the pane.
const AGENT: &str = "acp";
const TIMEOUT: Duration = Duration::from_secs(2);
/// How long a failed announcement waits before it is sent again.
const RETRY: Duration = Duration::from_secs(2);
/// How many times a prompt's title and tab name are sent before giving up.
const TITLE_ATTEMPTS: u32 = 5;
const MAX_RESPONSE: u64 = 64 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub pane: String,
    pub socket: PathBuf,
}

impl Target {
    /// The pane this process runs in, when Herdr started it.
    pub(crate) fn from_env() -> Option<Self> {
        let pane = std::env::var("HERDR_PANE_ID")
            .ok()
            .filter(|v| !v.is_empty())?;
        let socket = std::env::var_os("HERDR_SOCKET_PATH").filter(|v| !v.is_empty())?;
        Some(Self {
            pane,
            socket: socket.into(),
        })
    }
}

#[derive(Default)]
struct Mailbox {
    closing: bool,
    /// The agent's new display name, after the chat switched agents.
    display: Option<String>,
    /// The attach endpoint, published once a delayed bind succeeds.
    endpoint: Option<String>,
    prompt: Option<String>,
    standing: Option<Standing>,
}

/// The state Herdr shows for a chat at `standing`. Herdr knows no failure or
/// sign-in: both wait on the person as a question does. An agent still
/// starting is idle, as one that went from working to idle would be announced
/// as finished.
fn state(standing: Standing) -> AgentStatus {
    match standing {
        Standing::Working => AgentStatus::Working,
        standing if standing.needs_user() => AgentStatus::Blocked,
        _ => AgentStatus::Idle,
    }
}

/// Replaces the standing waiting to be reported.
pub(crate) struct Report(Arc<(Mutex<Mailbox>, Condvar)>);

impl Report {
    pub(crate) fn report(&self, standing: Standing) {
        let (lock, wake) = &*self.0;
        lock.lock().unwrap_or_else(PoisonError::into_inner).standing = Some(standing);
        wake.notify_one();
    }

    /// Shows another agent's name for the pane, and on its tab where the
    /// tab still shows the one before.
    pub(crate) fn rename(&self, display: String) {
        let (lock, wake) = &*self.0;
        lock.lock().unwrap_or_else(PoisonError::into_inner).display = Some(display);
        wake.notify_one();
    }

    /// Replaces the prompt waiting to name the pane and its tab.
    pub(crate) fn prompt(&self, prompt: String) {
        let (lock, wake) = &*self.0;
        lock.lock().unwrap_or_else(PoisonError::into_inner).prompt = Some(prompt);
        wake.notify_one();
    }

    /// Publishes an attach endpoint that became available after startup.
    pub(crate) fn endpoint(&self, endpoint: String) {
        let (lock, wake) = &*self.0;
        lock.lock().unwrap_or_else(PoisonError::into_inner).endpoint = Some(endpoint);
        wake.notify_one();
    }
}

pub(crate) struct Reporter {
    handle: Option<thread::JoinHandle<()>>,
    mailbox: Arc<(Mutex<Mailbox>, Condvar)>,
}

/// Which pane backend a chat reports to, in precedence order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaneBackend {
    Core,
    Herdr1,
    Tmux,
    None,
}

/// Chooses the pane backend for this process.
///
/// A `herdr-core` daemon started from a Herdr 1 pane can pass that pane's
/// `HERDR_PANE_ID` into its shells, so the injected `herdr-core` identity takes
/// precedence over an inherited Herdr 1 target. Inside tmux under `herdr-core`,
/// tmux owns the foreground pane so tmux wins over `herdr-core`. Outside
/// `herdr-core`, Herdr 1 keeps precedence over tmux.
fn choose_backend(has_herdr1: bool, has_core: bool, has_tmux: bool) -> PaneBackend {
    if has_core {
        if has_tmux {
            PaneBackend::Tmux
        } else {
            PaneBackend::Core
        }
    } else if has_herdr1 {
        PaneBackend::Herdr1
    } else if has_tmux {
        PaneBackend::Tmux
    } else {
        PaneBackend::None
    }
}

impl Reporter {
    /// Starts the appropriate pane reporter for this process: `herdr-core`
    /// (preferred over an inherited Herdr 1 pane), tmux, or Herdr 1.
    pub(crate) fn for_pane(
        target: Option<&Target>,
        display: String,
        endpoint: Option<String>,
        wait_for_endpoint: bool,
    ) -> Result<Option<Self>> {
        let core_target = core::CoreTarget::from_env();
        #[cfg(feature = "tmux")]
        let has_tmux = sheprd_tmux::Tmux::caller().is_some();
        #[cfg(not(feature = "tmux"))]
        let has_tmux = false;
        match choose_backend(target.is_some(), core_target.is_some(), has_tmux) {
            PaneBackend::Core => {
                let Some(core_target) = core_target else {
                    return Ok(None);
                };
                Self::on_core_target(core_target, endpoint, wait_for_endpoint)
            }
            PaneBackend::Herdr1 => {
                let Some(target) = target else {
                    return Ok(None);
                };
                Self::start(target.clone(), display, endpoint).map(Some)
            }
            PaneBackend::Tmux => {
                #[cfg(feature = "tmux")]
                {
                    Self::on_tmux(display, endpoint)
                }
                #[cfg(not(feature = "tmux"))]
                {
                    let _ = (display, endpoint);
                    Ok(None)
                }
            }
            PaneBackend::None => Ok(None),
        }
    }

    /// Starts reporting for `target`; `endpoint` is the token Sheprd finds the
    /// chat by, absent when the chat does not listen.
    pub(crate) fn start(target: Target, display: String, endpoint: Option<String>) -> Result<Self> {
        let mailbox = Arc::new((Mutex::new(Mailbox::default()), Condvar::new()));
        let shared = Arc::clone(&mailbox);
        let handle = thread::Builder::new()
            .name("herdr-report".to_owned())
            .spawn(move || run(&target, &display, endpoint.as_deref(), &shared))?;
        Ok(Self {
            handle: Some(handle),
            mailbox,
        })
    }

    /// A handle the session reports through.
    pub(crate) fn handle(&self) -> Report {
        Report(Arc::clone(&self.mailbox))
    }

    /// Withdraws the pane's agent and token, then waits briefly for Herdr.
    pub(crate) fn close(mut self) {
        let (lock, wake) = &*self.mailbox;
        lock.lock().unwrap_or_else(PoisonError::into_inner).closing = true;
        wake.notify_one();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn run(
    target: &Target,
    display: &str,
    endpoint: Option<&str>,
    mailbox: &(Mutex<Mailbox>, Condvar),
) {
    let mut display = display.to_owned();
    let mut endpoint = endpoint.map(str::to_owned);
    let mut seq = Sequence::default();
    // Whether the agent was reported, so closing withdraws it, and whether
    // the token reached Herdr: until it has, the native view cannot find
    // the chat, so a failed announcement is sent again after `RETRY`.
    let mut reported = false;
    let mut announced = false;
    // The state Herdr has not taken yet, sent again after `RETRY`: a chat
    // may stay in one for hours, and nothing else would correct the pane.
    let mut unsent: Option<AgentStatus> = None;
    // The tab label this chat gave last, so a label the user typed since
    // is left alone, and closing puts the agent's name back.
    let mut given: Option<String> = None;
    // The first prompt's workspace rename, tracked separately from `title` so
    // a later prompt arriving during a retry does not overwrite the first.
    enum WorkspaceName {
        Pending,
        Retry { label: String, attempts: u32 },
        Done,
    }
    let mut workspace_name = WorkspaceName::Pending;
    // The latest prompt's title until Herdr has it and the tab is named,
    // tried again after `RETRY` up to `TITLE_ATTEMPTS` times.
    let mut title: Option<(String, u32)> = None;
    // After a switch of agents, the name the tab may still show, until the
    // tab takes the new agent's name; tried again after `RETRY` up to
    // `TITLE_ATTEMPTS` times, as a later prompt would otherwise take a
    // label left with the old name for one the user gave.
    let mut relabel: Option<(String, u32)> = None;
    loop {
        let (standing, renamed, bound_endpoint, prompt, closing) = {
            let (lock, wake) = mailbox;
            let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
            while state.standing.is_none()
                && state.display.is_none()
                && state.endpoint.is_none()
                && state.prompt.is_none()
                && !state.closing
            {
                if unsent.is_some()
                    || reported
                        && (!announced
                            || title.is_some()
                            || relabel.is_some()
                            || matches!(workspace_name, WorkspaceName::Retry { .. }))
                {
                    let (next, waited) = wake
                        .wait_timeout(state, RETRY)
                        .unwrap_or_else(PoisonError::into_inner);
                    state = next;
                    if waited.timed_out() {
                        break;
                    }
                } else {
                    state = wake.wait(state).unwrap_or_else(PoisonError::into_inner);
                }
            }
            (
                state.standing.take(),
                state.display.take(),
                state.endpoint.take(),
                state.prompt.take(),
                state.closing,
            )
        };
        if let Some(bound) = bound_endpoint {
            endpoint = Some(bound);
            announced = false;
        }
        if let Some(renamed) = renamed.filter(|renamed| *renamed != display) {
            // The tab still named after the agent before takes the new
            // name below, and the pane's metadata goes out again with it.
            // Two quick switches still rename from the name it shows. Once a
            // prompt has named the tab, switching agents leaves that title.
            if given.is_none() {
                let shown = relabel
                    .take()
                    .map_or_else(|| display.clone(), |(shown, _)| shown);
                relabel = Some((shown, 0));
            }
            display = renamed;
            announced = false;
        }
        unsent = standing.map(state).or(unsent);
        if let Some(status) = unsent.filter(|_| !closing) {
            if report_state(target, status, &mut seq).is_ok() {
                unsent = None;
            }
            reported = true;
        }
        if reported
            && !closing
            && let Some((shown, attempts)) = relabel.take()
        {
            match rename_tab(target, &shown, None, &display, false) {
                Ok((true, _)) => given = None,
                // A label the user gave stays.
                Ok((false, _)) => {}
                Err(_) if attempts + 1 < TITLE_ATTEMPTS => relabel = Some((shown, attempts + 1)),
                Err(_) => {}
            }
        }
        if reported && !announced && !closing {
            let mut tokens = serde_json::Map::new();
            if let Some(endpoint) = endpoint.as_deref() {
                tokens.insert(sheprd_chat_protocol::TOKEN.to_owned(), json!(endpoint));
            }
            announced = call(
                &target.socket,
                "pane.report_metadata",
                json!({"pane_id": target.pane, "source": SOURCE, "agent": AGENT,
                    "display_agent": display, "tokens": tokens, "seq": seq.next()}),
            )
            .is_ok();
        }
        if let Some(latest) = prompt.as_deref().and_then(naming::title) {
            if matches!(workspace_name, WorkspaceName::Pending) {
                workspace_name = WorkspaceName::Retry {
                    label: naming::label(&latest),
                    attempts: 0,
                };
            }
            title = Some((latest, 0));
        }
        let mut workspace_id = None;
        if reported
            && !closing
            && let Some((latest, attempts)) = title.take()
        {
            let titled = call(
                &target.socket,
                "pane.report_metadata",
                // A report without clear flags replaces what this source
                // reported before, so the display name goes with the title
                // or clients fall back to `acp` and lose the agent's logo.
                json!({"pane_id": target.pane, "source": SOURCE, "agent": AGENT,
                    "display_agent": display, "title": latest, "seq": seq.next()}),
            )
            .is_ok();
            let label = naming::label(&latest);
            let (named, tab_workspace) =
                match rename_tab(target, &display, given.as_deref(), &label, true) {
                    Ok((true, workspace_id)) => {
                        given = Some(label);
                        (true, workspace_id)
                    }
                    Ok((false, workspace_id)) => (true, workspace_id),
                    Err(_) => (false, None),
                };
            workspace_id = tab_workspace;
            if !(titled && named) && attempts + 1 < TITLE_ATTEMPTS {
                title = Some((latest, attempts + 1));
            }
        }
        if reported
            && !closing
            && matches!(workspace_name, WorkspaceName::Retry { .. })
            && let WorkspaceName::Retry { label, attempts } =
                std::mem::replace(&mut workspace_name, WorkspaceName::Done)
        {
            match rename_workspace(target, workspace_id.as_deref(), &label) {
                Ok(_) => workspace_name = WorkspaceName::Done,
                Err(_) if attempts + 1 < TITLE_ATTEMPTS => {
                    workspace_name = WorkspaceName::Retry {
                        label,
                        attempts: attempts + 1,
                    };
                }
                Err(_) => workspace_name = WorkspaceName::Done,
            }
        }
        if closing {
            if let Some(given) = &given {
                let _ = rename_tab(target, &display, Some(given), &display, false);
            }
            if reported {
                let _ = call(
                    &target.socket,
                    "pane.report_metadata",
                    json!({"pane_id": target.pane, "source": SOURCE, "agent": AGENT,
                        "tokens": {sheprd_chat_protocol::TOKEN: null}, "clear_display_agent": true,
                        "clear_title": true, "seq": seq.next()}),
                );
                let _ = call(
                    &target.socket,
                    "pane.release_agent",
                    json!({"pane_id": target.pane, "source": SOURCE, "agent": AGENT,
                        "seq": seq.next()}),
                );
            }
            return;
        }
    }
}

/// Reports the agent's `state`, taking the pane back when another source
/// holds its session.
///
/// The agent inherits the pane's Herdr variables, so its own Herdr
/// integration, such as Claude Code's `SessionStart` hook, can report a
/// session for the pane. Herdr then answers this chat's reports with `ok` but
/// ignores them, leaving the pane and its workspace at the last state it
/// kept. Clearing this source's authority also drops that session, so the
/// report sent again is the one Herdr keeps. The session is not one Herdr
/// should resume either: resuming it would replace the chat with the agent's
/// own terminal interface.
fn report_state(target: &Target, state: AgentStatus, seq: &mut Sequence) -> Result<()> {
    let report = |seq: u64| {
        call(
            &target.socket,
            "pane.report_agent",
            json!({"pane_id": target.pane, "source": SOURCE, "agent": AGENT,
                "state": state, "seq": seq}),
        )
    };
    report(seq.next())?;
    let pane = call(&target.socket, "pane.get", json!({"pane_id": target.pane}))?;
    let claimed = pane
        .pointer("/pane/agent_session/source")
        .and_then(Value::as_str)
        .is_some_and(|source| source != SOURCE);
    if !claimed {
        return Ok(());
    }
    call(
        &target.socket,
        "pane.clear_agent_authority",
        json!({"pane_id": target.pane, "source": SOURCE, "seq": seq.next()}),
    )?;
    report(seq.next())?;
    Ok(())
}

/// Report sequence numbers that keep increasing across restarts in one pane,
/// since Herdr ignores a report older than the last one from its source.
#[derive(Default)]
struct Sequence(u64);

impl Sequence {
    fn next(&mut self) -> u64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
            });
        self.0 = now.max(self.0 + 1);
        self.0
    }
}

/// Renames the pane's tab to `label` when its label now is one this chat
/// may replace, and, with `alone`, only while the chat is its one pane;
/// returns whether the tab has `label` afterwards and the tab's workspace id.
///
/// Herdr's API has no conditional rename, so a name the user saves between
/// `tab.get` and `tab.rename` is replaced; reading the label right before
/// the write keeps that gap to one round trip.
fn rename_tab(
    target: &Target,
    display: &str,
    given: Option<&str>,
    label: &str,
    alone: bool,
) -> Result<(bool, Option<String>)> {
    let pane = call(&target.socket, "pane.get", json!({"pane_id": target.pane}))?;
    let tab_id = pane
        .pointer("/pane/tab_id")
        .and_then(Value::as_str)
        .ok_or(Error::HerdrAnswer("tab"))?;
    let tab = call(&target.socket, "tab.get", json!({"tab_id": tab_id}))?;
    let workspace_id = tab
        .pointer("/tab/workspace_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let current = tab
        .pointer("/tab/label")
        .and_then(Value::as_str)
        .ok_or(Error::HerdrAnswer("tab label"))?;
    if current == label {
        return Ok((true, workspace_id));
    }
    let panes = tab.pointer("/tab/pane_count").and_then(Value::as_u64);
    if alone && panes != Some(1) {
        return Ok((false, workspace_id));
    }
    let numbered = if naming::number_like(current) {
        numbered_label(target, &tab, tab_id)?
    } else {
        None
    };
    if !naming::replaceable(current, display, given, numbered.as_deref()) {
        return Ok((false, workspace_id));
    }
    call(
        &target.socket,
        "tab.rename",
        json!({"tab_id": tab_id, "label": label}),
    )?;
    Ok((true, workspace_id))
}

/// Renames the pane's workspace to `label` once if it still holds a generated
/// worktree placeholder name (such as `worktree-green-meadow-54ab`). Main
/// checkouts and user-named spaces are left untouched.
fn rename_workspace(target: &Target, workspace_id: Option<&str>, label: &str) -> Result<bool> {
    let workspace_id = match workspace_id {
        Some(id) => id.to_owned(),
        None => {
            let pane = call(&target.socket, "pane.get", json!({"pane_id": target.pane}))?;
            let tab_id = pane
                .pointer("/pane/tab_id")
                .and_then(Value::as_str)
                .ok_or(Error::HerdrAnswer("tab"))?;
            let tab = call(&target.socket, "tab.get", json!({"tab_id": tab_id}))?;
            let Some(id) = tab.pointer("/tab/workspace_id").and_then(Value::as_str) else {
                return Ok(false);
            };
            id.to_owned()
        }
    };
    let workspace = call(
        &target.socket,
        "workspace.get",
        json!({"workspace_id": workspace_id}),
    )?;
    let Some(current) = workspace
        .pointer("/workspace/label")
        .and_then(Value::as_str)
    else {
        return Ok(false);
    };
    if workspace
        .pointer("/workspace/worktree/is_linked_worktree")
        .and_then(Value::as_bool)
        == Some(false)
    {
        return Ok(false);
    }
    if current == label || !sheprd_chat_protocol::naming::generated_workspace(current) {
        return Ok(false);
    }
    call(
        &target.socket,
        "workspace.rename",
        json!({"workspace_id": workspace_id, "label": label}),
    )?;
    Ok(true)
}

/// The label Herdr shows for the tab `tab_id` while it has no name of its
/// own: its place among its workspace's tabs, from one. A number the user
/// typed is left alone unless it happens to be that one.
fn numbered_label(target: &Target, tab: &Value, tab_id: &str) -> Result<Option<String>> {
    let workspace = tab
        .pointer("/tab/workspace_id")
        .and_then(Value::as_str)
        .ok_or(Error::HerdrAnswer("tab workspace"))?;
    let list = call(
        &target.socket,
        "tab.list",
        json!({"workspace_id": workspace}),
    )?;
    let tabs = list
        .get("tabs")
        .and_then(Value::as_array)
        .ok_or(Error::HerdrAnswer("tab list"))?;
    Ok(tabs
        .iter()
        .position(|tab| tab.get("tab_id").and_then(Value::as_str) == Some(tab_id))
        .map(|index| (index + 1).to_string()))
}

/// Calls `method` and returns its result.
fn call(socket: &std::path::Path, method: &str, params: Value) -> Result<Value> {
    let mut stream = connect(socket)?;
    let request = json!({"id": format!("herdr-acp-{method}"), "method": method, "params": params});
    let mut line = serde_json::to_vec(&request).map_err(Error::Encode)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()?;
    let mut response = String::new();
    BufReader::new(stream.take(MAX_RESPONSE)).read_line(&mut response)?;
    let response: Value = serde_json::from_str(&response).map_err(Error::Encode)?;
    match response.get("error") {
        Some(error) => Err(Error::HerdrApi(error.to_string())),
        None => Ok(response.get("result").cloned().unwrap_or(Value::Null)),
    }
}

/// Herdr's API endpoint: a socket on Unix, and on Windows the named pipe
/// Herdr derives from the same path, which `sheprd_client::Stream` maps alike.
fn connect(socket: &std::path::Path) -> Result<sheprd_client::Stream> {
    // Only the Windows stream needs `&mut` to set its timeouts.
    #[cfg_attr(unix, allow(unused_mut))]
    let mut stream = sheprd_client::Stream::connect(socket)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

#[cfg(test)]
mod tests;
