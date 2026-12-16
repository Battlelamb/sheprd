//! Native `sheprd-acp daemon` terminals, chats, and shared `Spaces` for
//! paired phones and web clients (`TerminalBackend::Sheprd`).

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use sheprd_backend::{Backend, Role, Size, SurfaceUpdate, Terminal, TerminalId};
use sheprd_chat_protocol::{Agent, ClientKind};
use sheprd_daemon::{
    client::{
        ConnectOptions, CreateChatRequest, DaemonClient, SheprdBackend, SpawnTerminalRequest,
        chat_run_state_to_agent_status,
    },
    paths::DaemonPaths,
    protocol::{BootPolicy, ChatRecord, StateSnapshot, TerminalRecord},
    scrollback::sanitize_replay,
};
use sheprd_session::spaces::{Edit, Workspace as SpaceWorkspace};
use tokio::sync::watch;

use super::{
    ApiMethod, ChatRow as Chat, CreatedWorkspace, Error, Hub, Layout, Result,
    Terminal as LayoutTerminal, TerminalPane, Workspace, core,
    layout::{MAX_CHATS, SHEPRD_UNLISTED},
    new_workspace::{Landing, NewWorkspace},
};

const DRAIN: Duration = Duration::from_millis(250);
const PENDING_SIZES: usize = 4;
const CAPTURE_BYTES: usize = 256 * 1024;
const PANE_PREFIX: &str = "sheprd:";
const CHAT_PANE_PREFIX: &str = "sheprd:chat:";
const TAB_PREFIX: &str = "sheprd-tab:";
const WORKSPACE_PREFIX: &str = "sheprd-ws:";

type Waker = Arc<dyn Fn() + Send + Sync>;

pub(super) fn preferred() -> bool {
    super::wake::settings_path()
        .is_some_and(|p| super::wake::chosen(&p) == sheprd_backend::TerminalBackend::Sheprd)
}

pub(super) fn socket_present() -> bool {
    DaemonPaths::discover()
        .ok()
        .is_some_and(|paths| paths.daemon_socket_path().exists())
}

pub(super) fn owns_params(params: &Value) -> bool {
    super::sessions::ID_KEYS.iter().any(|key| {
        params[key]
            .as_str()
            .is_some_and(|id| id.starts_with(PANE_PREFIX) || id.starts_with(TAB_PREFIX))
    })
}

pub(super) fn is_workspace(id: &str) -> bool {
    id == SHEPRD_UNLISTED || id.starts_with(WORKSPACE_PREFIX)
}

pub(super) fn connect_client(auto_start: bool) -> Result<DaemonClient> {
    DaemonClient::connect_default(ConnectOptions {
        client: ClientKind::Remote,
        auto_start,
        ..ConnectOptions::default()
    })
    .map_err(Error::from)
}

/// Polls the local `sheprd-acp daemon` and merges its shared spaces, terminals,
/// and chats into `base`.
pub(super) fn with_chats(base: watch::Receiver<Arc<Layout>>) -> watch::Receiver<Arc<Layout>> {
    let (sender, source) = watch::channel(Arc::new(Layout::default()));
    let (merged, result) = watch::channel(Arc::new(Layout::default()));
    tokio::spawn(core::merge_sources(merged, base, source));

    tokio::spawn(async move {
        let mut checkouts = core::checkouts::Checkouts::default();
        loop {
            let mut held = std::mem::take(&mut checkouts);
            let Ok((next, held)) = tokio::task::spawn_blocking(move || {
                let mut layout = poll_daemon();
                held.fill(&mut layout, std::time::Instant::now());
                (layout, held)
            })
            .await
            else {
                return;
            };
            checkouts = held;
            let interval = if next.connected { 2 } else { 10 };
            sender.send_if_modified(|current| {
                if **current == next {
                    return false;
                }
                *current = Arc::new(next);
                true
            });
            tokio::select! {
                () = sender.closed() => return,
                () = tokio::time::sleep(Duration::from_secs(interval)) => {}
            }
        }
    });
    result
}

fn poll_daemon() -> Layout {
    let selected = preferred();
    if !selected && !socket_present() {
        return Layout::default();
    }
    let Ok(client) = connect_client(selected) else {
        return Layout::default();
    };
    let Ok(snapshot) = client.list_state() else {
        return Layout::default();
    };
    if !selected && snapshot.terminals.is_empty() && snapshot.chats.is_empty() {
        return Layout::default();
    }
    project_state_snapshot(&snapshot)
}

fn ensure_workspace(
    workspaces: &mut Vec<Workspace>,
    by_id: &HashMap<String, usize>,
    unlisted_idx: &mut Option<usize>,
    ws_id: Option<&str>,
    cwd: &str,
) -> usize {
    if let Some(id) = ws_id
        && let Some(&idx) = by_id.get(id)
    {
        return idx;
    }
    if let Some(idx) = *unlisted_idx {
        return idx;
    }
    let idx = workspaces.len();
    workspaces.push(Workspace {
        id: SHEPRD_UNLISTED.to_owned(),
        label: "Sheprd".to_owned(),
        branch: None,
        cwd: cwd.to_owned(),
        worktree: None,
        session: None,
        chats: Vec::new(),
        terminals: Vec::new(),
    });
    *unlisted_idx = Some(idx);
    idx
}

/// Projects a daemon [`StateSnapshot`] (shared `Spaces` + terminals + chats)
/// into the phone/web [`Layout`] model. Pure and unit-testable.
pub(super) fn project_state_snapshot(snapshot: &StateSnapshot) -> Layout {
    let mut workspaces: Vec<Workspace> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();

    for ws in snapshot.spaces.workspaces() {
        let idx = workspaces.len();
        by_id.insert(ws.id.clone(), idx);
        workspaces.push(Workspace {
            id: format!("{WORKSPACE_PREFIX}{}", ws.id),
            label: ws.label.clone(),
            branch: None,
            cwd: ws.cwd.clone(),
            worktree: None,
            session: None,
            chats: Vec::new(),
            terminals: Vec::new(),
        });
    }

    let mut unlisted_idx: Option<usize> = None;

    let mut working = 0usize;
    let mut listed_chats = 0usize;
    for chat in snapshot.chats.iter().filter(|c| !c.archived) {
        if listed_chats >= MAX_CHATS {
            break;
        }
        listed_chats += 1;
        let status = chat_run_state_to_agent_status(chat.run_state);
        if status == sheprd_client::protocol::AgentStatus::Working {
            working += 1;
        }
        let idx = ensure_workspace(
            &mut workspaces,
            &by_id,
            &mut unlisted_idx,
            chat.workspace_id.as_deref(),
            &chat.cwd,
        );
        let pane = format!("{CHAT_PANE_PREFIX}{}", chat.thread_id);
        let tab = format!("{TAB_PREFIX}chat:{}", chat.thread_id);
        workspaces[idx].chats.push(Chat {
            pane,
            tab,
            endpoint: chat.endpoint_id.clone(),
            agent: Some(chat.agent.name().to_owned()),
            title: chat
                .title
                .clone()
                .unwrap_or_else(|| chat.agent.name().to_owned()),
            named: chat.title.is_some(),
            status,
        });
    }

    let term_by_id: HashMap<&TerminalId, &TerminalRecord> = snapshot
        .terminals
        .iter()
        .filter(|t| !t.closed)
        .map(|t| (&t.id, t))
        .collect();
    let mut placed_terminals: HashSet<TerminalId> = HashSet::new();

    for tab in snapshot.spaces.tabs() {
        let mut panes = Vec::new();
        let mut first_cwd = None;
        for id in tab.panes.terminals() {
            if let Some(rec) = term_by_id.get(id) {
                placed_terminals.insert(rec.id.clone());
                if first_cwd.is_none() && !rec.cwd.is_empty() {
                    first_cwd = Some(rec.cwd.clone());
                }
                panes.push(TerminalPane {
                    pane: format!("{PANE_PREFIX}{}", rec.id.as_str()),
                    label: rec.label.clone().or_else(|| rec.title.clone()),
                    cwd: (!rec.cwd.is_empty()).then(|| rec.cwd.clone()),
                    focused: panes.is_empty(),
                    job: None,
                });
            }
        }
        if panes.is_empty() {
            continue;
        }
        let idx = ensure_workspace(
            &mut workspaces,
            &by_id,
            &mut unlisted_idx,
            Some(tab.workspace_id.as_str()),
            first_cwd.as_deref().unwrap_or(""),
        );
        workspaces[idx].terminals.push(LayoutTerminal {
            tab: format!("{TAB_PREFIX}{}", tab.id),
            label: tab
                .name
                .clone()
                .or_else(|| panes[0].label.clone())
                .unwrap_or_else(|| "shell".to_owned()),
            cwd: first_cwd,
            panes,
            zoomed: tab.zoomed.is_some(),
            agent: None,
            agents: Vec::new(),
            convert: None,
        });
    }

    for rec in snapshot.terminals.iter().filter(|t| !t.closed) {
        if placed_terminals.contains(&rec.id) {
            continue;
        }
        let idx = ensure_workspace(
            &mut workspaces,
            &by_id,
            &mut unlisted_idx,
            rec.workspace_id.as_deref(),
            &rec.cwd,
        );
        let pane_id = format!("{PANE_PREFIX}{}", rec.id.as_str());
        let label = rec
            .label
            .clone()
            .or_else(|| rec.title.clone())
            .unwrap_or_else(|| "shell".to_owned());
        workspaces[idx].terminals.push(LayoutTerminal {
            tab: format!("{TAB_PREFIX}{}", rec.id.as_str()),
            label: label.clone(),
            cwd: (!rec.cwd.is_empty()).then(|| rec.cwd.clone()),
            panes: vec![TerminalPane {
                pane: pane_id,
                label: Some(label),
                cwd: (!rec.cwd.is_empty()).then(|| rec.cwd.clone()),
                focused: true,
                job: None,
            }],
            zoomed: false,
            agent: None,
            agents: Vec::new(),
            convert: None,
        });
    }

    Layout {
        connected: true,
        boot: snapshot.boot_id.as_str().to_owned(),
        working,
        workspaces,
    }
}

/// Holds a native Sheprd daemon terminal at a phone's viewport size until dropped.
pub(crate) struct Hold {
    alive: Arc<AtomicBool>,
    sizes: SyncSender<Size>,
    stop: Arc<AtomicBool>,
    wake: Option<Waker>,
}

impl Hold {
    pub(in crate::hub) fn open(pane: &str, cols: u16, rows: u16) -> Result<Self> {
        let id = parse_terminal_pane(pane)?;
        let size = Size::new(cols, rows).map_err(|_| Error::Response)?;
        let client = connect_client(false)?;
        let backend = SheprdBackend::new(client, 0);
        let mut terminal = backend.attach(&id, size, Role::Active)?;
        terminal.resize(size)?;
        let wake = terminal.waker();
        let (sizes, pending) = sync_channel(PENDING_SIZES);
        let alive = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let (running, stopping) = (Arc::clone(&alive), Arc::clone(&stop));
        thread::Builder::new()
            .name("sheprd-phone-size".into())
            .spawn(move || {
                drain_hold(terminal, &pending, &stopping);
                running.store(false, Ordering::Release);
            })
            .map_err(|_| Error::NotConnected)?;
        Ok(Self {
            alive,
            sizes,
            stop,
            wake,
        })
    }

    pub(crate) fn is_attached(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) -> bool {
        let Ok(size) = Size::new(cols, rows) else {
            return false;
        };
        if !self.is_attached() || self.sizes.try_send(size).is_err() {
            return false;
        }
        if let Some(wake) = &self.wake {
            wake();
        }
        true
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(wake) = &self.wake {
            wake();
        }
    }
}

fn drain_hold(mut terminal: impl Terminal, sizes: &Receiver<Size>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        loop {
            match sizes.try_recv() {
                Ok(size) => {
                    if terminal.resize(size).is_err() {
                        return;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        match terminal.next(DRAIN) {
            Ok(updates) if updates.iter().any(|u| matches!(u, SurfaceUpdate::Ended(_))) => return,
            Ok(_) => {}
            Err(_) => return,
        }
    }
}

fn parse_terminal_pane(pane: &str) -> Result<TerminalId> {
    pane.strip_prefix(PANE_PREFIX)
        .filter(|rest| !rest.starts_with("chat:"))
        .and_then(|id| TerminalId::new(id).ok())
        .ok_or(Error::UnknownChat)
}

fn raw_workspace_id(workspace: &str) -> Option<String> {
    if workspace == SHEPRD_UNLISTED {
        None
    } else {
        Some(
            workspace
                .strip_prefix(WORKSPACE_PREFIX)
                .unwrap_or(workspace)
                .to_owned(),
        )
    }
}

/// Encodes a phone/Herdr key name into PTY bytes.
pub(super) fn encode_key(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "Enter" | "Return" => b"\r",
        "Tab" => b"\t",
        "Escape" | "Esc" => b"\x1b",
        "Backspace" | "BSpace" => b"\x7f",
        "Space" => b" ",
        "Up" => b"\x1b[A",
        "Down" => b"\x1b[B",
        "Right" => b"\x1b[C",
        "Left" => b"\x1b[D",
        "Home" => b"\x1b[H",
        "End" => b"\x1b[F",
        "PageUp" | "PPage" => b"\x1b[5~",
        "PageDown" | "NPage" => b"\x1b[6~",
        "C-c" | "Ctrl+C" => b"\x03",
        "C-d" | "Ctrl+D" => b"\x04",
        "C-z" | "Ctrl+Z" => b"\x1a",
        "C-l" | "Ctrl+L" => b"\x0c",
        _ => return None,
    })
}

pub(super) fn open_chat(agent: Agent, workspace: &str, cwd: &str) -> Result<String> {
    let client = connect_client(true)?;
    let record: ChatRecord = client.create_chat(CreateChatRequest {
        workspace_id: raw_workspace_id(workspace),
        cwd: cwd.to_owned(),
        agent,
        model: None,
        mode: None,
        auto_accept: false,
        prompt: None,
        title: None,
    })?;
    Ok(format!("{CHAT_PANE_PREFIX}{}", record.thread_id))
}

pub(super) fn open_shell(workspace: &str, cwd: &str) -> Result<String> {
    let client = connect_client(true)?;
    let record = client.spawn_terminal(SpawnTerminalRequest {
        workspace_id: raw_workspace_id(workspace),
        cwd: cwd.to_owned(),
        argv: Vec::new(),
        env: Vec::new(),
        cols: 80,
        rows: 24,
        boot_policy: BootPolicy::Shell,
        label: None,
    })?;
    Ok(format!("{PANE_PREFIX}{}", record.id.as_str()))
}

pub(super) fn create_workspace_sync(
    new: &NewWorkspace<'_>,
    landing: &Landing,
) -> Result<CreatedWorkspace> {
    let client = connect_client(true)?;
    let ws_id = format!("ws-{}", uuid::Uuid::new_v4().simple());
    let label = new
        .title
        .map(str::to_owned)
        .or_else(|| {
            Path::new(new.cwd)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "Sheprd".to_owned());
    let _ = client.spaces_edit(&[Edit::KeepWorkspace(SpaceWorkspace {
        id: ws_id.clone(),
        label,
        custom: new.title.is_some(),
        cwd: new.cwd.to_owned(),
    })]);
    let pane = match landing {
        Landing::Chat(agent, _) => {
            let chat = client.create_chat(CreateChatRequest {
                workspace_id: Some(ws_id.clone()),
                cwd: new.cwd.to_owned(),
                agent: *agent,
                model: None,
                mode: None,
                auto_accept: false,
                prompt: None,
                title: new.title.map(str::to_owned),
            })?;
            format!("{CHAT_PANE_PREFIX}{}", chat.thread_id)
        }
        Landing::Shell | Landing::Agent(_) | Landing::T3 { .. } => {
            let argv = match landing {
                Landing::Agent(kind) => vec![kind.binary().to_owned()],
                _ => Vec::new(),
            };
            let term = client.spawn_terminal(SpawnTerminalRequest {
                workspace_id: Some(ws_id.clone()),
                cwd: new.cwd.to_owned(),
                argv,
                env: Vec::new(),
                cols: 80,
                rows: 24,
                boot_policy: BootPolicy::Shell,
                label: new.title.map(str::to_owned),
            })?;
            format!("{PANE_PREFIX}{}", term.id.as_str())
        }
    };
    Ok(CreatedWorkspace {
        workspace: format!("{WORKSPACE_PREFIX}{ws_id}"),
        pane,
    })
}

impl Hub {
    pub(in crate::hub) async fn sheprd_call(
        &self,
        method: ApiMethod,
        params: Value,
    ) -> Result<Value> {
        let layout = self.layout();
        tokio::task::spawn_blocking(move || call_sync(method, &params, &layout))
            .await
            .map_err(|_| Error::NotConnected)?
    }
}

fn call_sync(method: ApiMethod, params: &Value, layout: &Layout) -> Result<Value> {
    let client = connect_client(false)?;
    match method {
        ApiMethod::PaneRead => {
            let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
            let id = parse_terminal_pane(pane)?;
            let raw = client.capture_terminal(&id, Some(CAPTURE_BYTES))?;
            let sanitized = sanitize_replay(&raw);
            let text = String::from_utf8_lossy(&sanitized).into_owned();
            let lines = text.lines().count();
            Ok(json!({
                "read": {
                    "text": text,
                    "history": lines,
                    "scroll": 0,
                    "lines": lines,
                }
            }))
        }
        ApiMethod::PaneSendKeys => {
            let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
            let id = parse_terminal_pane(pane)?;
            let keys = params["keys"].as_array().ok_or(Error::Response)?;
            let mut bytes = Vec::new();
            for key in keys {
                let name = key.as_str().ok_or(Error::Response)?;
                if let Some(encoded) = encode_key(name) {
                    bytes.extend_from_slice(encoded);
                } else {
                    bytes.extend_from_slice(name.as_bytes());
                }
            }
            if !bytes.is_empty() {
                client.send_terminal_input(&id, bytes)?;
            }
            Ok(json!({}))
        }
        ApiMethod::PaneSendText => {
            let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
            let id = parse_terminal_pane(pane)?;
            let text = params["text"].as_str().ok_or(Error::Response)?;
            client.send_terminal_input(&id, text.as_bytes().to_vec())?;
            Ok(json!({}))
        }
        ApiMethod::PaneSendInput => {
            let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
            let id = parse_terminal_pane(pane)?;
            let mut bytes = Vec::new();
            if let Some(text) = params["text"].as_str() {
                bytes.extend_from_slice(text.as_bytes());
            }
            if let Some(keys) = params["keys"].as_array() {
                for key in keys {
                    if let Some(name) = key.as_str() {
                        if let Some(encoded) = encode_key(name) {
                            bytes.extend_from_slice(encoded);
                        } else {
                            bytes.extend_from_slice(name.as_bytes());
                        }
                    }
                }
            }
            if !bytes.is_empty() {
                client.send_terminal_input(&id, bytes)?;
            }
            Ok(json!({}))
        }
        ApiMethod::PaneClose => {
            let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
            let id = parse_terminal_pane(pane)?;
            client.kill_terminal(&id)?;
            Ok(json!({}))
        }
        ApiMethod::TabClose => {
            let tab = params["tab_id"].as_str().ok_or(Error::UnknownChat)?;
            let ids: Vec<TerminalId> = layout
                .workspaces
                .iter()
                .flat_map(|ws| ws.terminals.iter())
                .filter(|t| t.tab == tab)
                .flat_map(|t| t.panes.iter())
                .filter_map(|p| parse_terminal_pane(&p.pane).ok())
                .collect();
            if ids.is_empty() {
                return Err(Error::UnknownChat);
            }
            for id in ids {
                client.kill_terminal(&id)?;
            }
            Ok(json!({}))
        }
        _ => Err(Error::Response),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use sheprd_chat_protocol::{EndpointId, thread::ThreadId};
    use sheprd_daemon::{boot::BootId, protocol::RunState};
    use sheprd_session::spaces::Spaces;

    #[test]
    fn projects_daemon_spaces_terminals_and_chats() {
        let mut spaces = Spaces::default();
        spaces
            .apply(Edit::KeepWorkspace(SpaceWorkspace {
                id: "w1".to_owned(),
                label: "App".to_owned(),
                custom: true,
                cwd: "/repo/app".to_owned(),
            }))
            .unwrap();
        let tid = TerminalId::new("sheprd-111").unwrap();
        let thread = ThreadId::random();
        let endpoint = EndpointId::random();
        let snapshot = StateSnapshot {
            seq: 3,
            boot_id: BootId::new("boot-1").unwrap(),
            spaces_version: 1,
            spaces,
            terminals: vec![TerminalRecord {
                id: tid,
                workspace_id: Some("w1".to_owned()),
                label: Some("dev".to_owned()),
                cwd: "/repo/app".to_owned(),
                argv: Vec::new(),
                env: Vec::new(),
                cols: 80,
                rows: 24,
                title: Some("zsh".to_owned()),
                osc7577: None,
                boot_policy: BootPolicy::Shell,
                run_state: RunState::Running,
                last_boot_id: None,
                holder_pid: Some(100),
                exit_code: None,
                updated_at: 1,
                closed: false,
            }],
            chats: vec![ChatRecord {
                thread_id: thread,
                endpoint_id: endpoint.clone(),
                workspace_id: Some("w1".to_owned()),
                cwd: "/repo/app".to_owned(),
                agent: Agent::Claude,
                adapter: 0,
                session_id: None,
                title: Some("Fix bug".to_owned()),
                run_state: RunState::Working,
                blocked_reason: None,
                last_tool: None,
                auto_continue: true,
                auto_resume_turn_id: None,
                auto_resume_count: 0,
                queued_prompts: Vec::new(),
                last_boot_id: None,
                worker_pid: Some(200),
                archived: false,
                updated_at: 2,
            }],
        };
        let layout = project_state_snapshot(&snapshot);
        assert!(layout.connected);
        assert_eq!(layout.working, 1);
        assert_eq!(layout.workspaces.len(), 1);
        let ws = &layout.workspaces[0];
        assert_eq!(ws.id, "sheprd-ws:w1");
        assert_eq!(ws.label, "App");
        assert_eq!(ws.terminals.len(), 1);
        assert_eq!(ws.terminals[0].panes[0].pane, "sheprd:sheprd-111");
        assert_eq!(ws.chats.len(), 1);
        assert_eq!(ws.chats[0].endpoint, endpoint);
        assert_eq!(ws.chats[0].title, "Fix bug");
    }

    #[test]
    fn encodes_common_terminal_keys() {
        assert_eq!(encode_key("Enter"), Some(&b"\r"[..]));
        assert_eq!(encode_key("C-c"), Some(&b"\x03"[..]));
        assert_eq!(encode_key("Up"), Some(&b"\x1b[A"[..]));
        assert_eq!(encode_key("unknown-key"), None);
    }
}
