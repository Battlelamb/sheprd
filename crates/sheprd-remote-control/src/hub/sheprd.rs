//! Native `sheprd-acp daemon` terminals, chats, and shared `Spaces` for
//! paired phones and web clients (`TerminalBackend::Sheprd`).

mod screen;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use sheprd_backend::{Backend, Role, Size, SurfaceUpdate, Terminal, TerminalId};
use sheprd_chat_protocol::{Agent, ClientKind, thread::ThreadId};
use sheprd_client::herdr::worktree;
use sheprd_daemon::{
    client::{
        ConnectOptions, CreateChatRequest, DaemonClient, SheprdBackend, SpawnTerminalRequest,
        chat_run_state_to_agent_status,
    },
    paths::DaemonPaths,
    protocol::{BootPolicy, ChatRecord, StateSnapshot, TerminalRecord},
};
use sheprd_session::spaces::{Edit, TabEdit, Workspace as SpaceWorkspace};
use tokio::sync::watch;

use super::{
    ApiMethod, ChatRow as Chat, CreatedWorkspace, Error, Hub, Layout, Result,
    Terminal as LayoutTerminal, TerminalPane, Workspace, core,
    launcher::Continuation,
    layout::{MAX_CHATS, SHEPRD_UNLISTED},
    new_workspace::{Landing, NewWorkspace},
};

const DRAIN: Duration = Duration::from_millis(250);
const PENDING_SIZES: usize = 4;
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
        .and_then(|paths| paths.daemon_socket_path().ok())
        .is_some_and(|socket| socket.exists())
}

pub(super) fn owns_params(params: &Value) -> bool {
    super::sessions::ID_KEYS.iter().any(|key| {
        params[key].as_str().is_some_and(|id| {
            id.starts_with(PANE_PREFIX)
                || id.starts_with(TAB_PREFIX)
                || id.starts_with(WORKSPACE_PREFIX)
        })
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
    for chat in snapshot
        .chats
        .iter()
        .filter(|c| !c.archived)
        .take(MAX_CHATS)
    {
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

fn active_holds() -> &'static Mutex<HashMap<TerminalId, (usize, Size)>> {
    static ACTIVE_HOLDS: OnceLock<Mutex<HashMap<TerminalId, (usize, Size)>>> = OnceLock::new();
    ACTIVE_HOLDS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Holds a native Sheprd daemon terminal at a phone's viewport size until
/// dropped, restoring the previous terminal size when the last phone hold ends.
pub(crate) struct Hold {
    id: TerminalId,
    client: DaemonClient,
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
        let saved_size = client
            .list_state()
            .ok()
            .and_then(|state| {
                state
                    .terminals
                    .into_iter()
                    .find(|rec| rec.id == id && !rec.closed)
                    .and_then(|rec| Size::new(rec.cols, rec.rows).ok())
            })
            .unwrap_or(size);
        {
            let mut holds = active_holds()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            holds
                .entry(id.clone())
                .and_modify(|(count, _)| *count += 1)
                .or_insert((1, saved_size));
        }
        let backend = SheprdBackend::new(client.clone(), 0);
        let attached = backend.attach(&id, size, Role::Active).and_then(|mut t| {
            t.resize(size)?;
            Ok(t)
        });
        let terminal = match attached {
            Ok(terminal) => terminal,
            Err(err) => {
                release_hold_size(&client, &id);
                return Err(err.into());
            }
        };
        let wake = terminal.waker();
        let (sizes, pending) = sync_channel(PENDING_SIZES);
        let alive = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let (running, stopping) = (Arc::clone(&alive), Arc::clone(&stop));
        if thread::Builder::new()
            .name("sheprd-phone-size".into())
            .spawn(move || {
                drain_hold(terminal, &pending, &stopping);
                running.store(false, Ordering::Release);
            })
            .is_err()
        {
            release_hold_size(&client, &id);
            return Err(Error::NotConnected);
        }
        Ok(Self {
            id,
            client,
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
        release_hold_size(&self.client, &self.id);
    }
}

fn release_hold_size(client: &DaemonClient, id: &TerminalId) {
    let restore = {
        let mut holds = active_holds()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match holds.get_mut(id) {
            Some((count, _)) if *count > 1 => {
                *count -= 1;
                None
            }
            Some(_) => holds.remove(id).map(|(_, saved)| saved),
            None => None,
        }
    };
    if let Some(saved) = restore {
        let _ = client.resize_terminal(id, saved.cols(), saved.rows());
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

pub(super) fn open_chat(
    agent: Agent,
    workspace: &str,
    cwd: &str,
    continuation: Option<Continuation>,
) -> Result<String> {
    let client = connect_client(true)?;
    let (resume_session_id, continue_from) = match continuation {
        Some(Continuation::Resume(session)) => (Some(session), None),
        Some(Continuation::New(id)) => (None, Some(id.to_string())),
        None => (None, None),
    };
    let record: ChatRecord = client.create_chat(CreateChatRequest {
        workspace_id: raw_workspace_id(workspace),
        cwd: cwd.to_owned(),
        agent,
        model: None,
        mode: None,
        auto_accept: false,
        prompt: None,
        title: None,
        resume_session_id,
        continue_from,
        find_file: None,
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
        labels: BTreeMap::new(),
    })?;
    Ok(format!("{PANE_PREFIX}{}", record.id.as_str()))
}

pub(super) fn create_workspace_sync(
    new: &NewWorkspace<'_>,
    landing: &Landing,
    worktree_root: Option<&Path>,
) -> Result<CreatedWorkspace> {
    let client = connect_client(true)?;
    let (target_cwd, added_worktree) = if let Some(branch) = new.branch {
        let root = worktree_root
            .ok_or(worktree::Error::NoHome)
            .map_err(core::Error::from)?;
        let repository = Path::new(new.cwd);
        let added =
            worktree::add_or_checkout(repository, branch, new.base.unwrap_or("HEAD"), root, || {
                false
            })
            .map_err(core::Error::from)?;
        let checkout = added.checkout.to_string_lossy().into_owned();
        (checkout, Some((repository.to_path_buf(), added, branch)))
    } else {
        (new.cwd.to_owned(), None)
    };
    let ws_id = format!("ws-{}", uuid::Uuid::new_v4().simple());
    let label = new
        .title
        .map(str::to_owned)
        .or_else(|| {
            Path::new(&target_cwd)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "Sheprd".to_owned());
    if let Err(err) = client.spaces_edit(&[Edit::KeepWorkspace(SpaceWorkspace {
        id: ws_id.clone(),
        label,
        custom: new.title.is_some(),
        cwd: target_cwd.clone(),
    })]) {
        if let Some((repo, added, branch)) = &added_worktree {
            let _ = worktree::remove_added(repo, added, branch);
        }
        return Err(err.into());
    }
    let pane = match landing {
        Landing::Chat(agent, launcher) => {
            let (resume_session_id, continue_from) = match &launcher.continuation {
                Some(Continuation::Resume(session)) => (Some(session.clone()), None),
                Some(Continuation::New(id)) => (None, Some(id.to_string())),
                None => (None, None),
            };
            let chat = client.create_chat(CreateChatRequest {
                workspace_id: Some(ws_id.clone()),
                cwd: target_cwd,
                agent: *agent,
                model: None,
                mode: None,
                auto_accept: false,
                prompt: None,
                title: new.title.map(str::to_owned),
                resume_session_id,
                continue_from,
                find_file: launcher.find.clone(),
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
                cwd: target_cwd,
                argv,
                env: Vec::new(),
                cols: 80,
                rows: 24,
                boot_policy: BootPolicy::Shell,
                label: new.title.map(str::to_owned),
                labels: BTreeMap::new(),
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
        ApiMethod::PaneRead
        | ApiMethod::PaneSendKeys
        | ApiMethod::PaneSendText
        | ApiMethod::PaneSendInput => screen::call(&client, method, params),
        ApiMethod::PaneRename => {
            let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
            let label = params["label"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if let Some(raw_thread) = pane.strip_prefix(CHAT_PANE_PREFIX) {
                let thread_id = raw_thread
                    .parse::<ThreadId>()
                    .map_err(|_| Error::UnknownChat)?;
                client.rename_chat(thread_id, label)?;
            } else {
                let id = parse_terminal_pane(pane)?;
                client.update_terminal_meta(&id, None, Some(label.clone()))?;
                if let Ok((spaces, _)) = client.spaces_get()
                    && let Some(tab) = spaces.tab_holding(&id)
                {
                    client.spaces_edit(&[Edit::Tab {
                        id: tab.id.clone(),
                        edit: TabEdit::RenamePane {
                            terminal: id,
                            name: label,
                        },
                    }])?;
                }
            }
            Ok(json!({}))
        }
        ApiMethod::TabRename => {
            let tab = params["tab_id"].as_str().ok_or(Error::UnknownChat)?;
            let label = params["label"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(Error::Response)?
                .to_owned();
            let raw = tab.strip_prefix(TAB_PREFIX).ok_or(Error::UnknownChat)?;
            if let Some(tid) = TerminalId::new(raw).ok().filter(TerminalId::is_sheprd) {
                client.update_terminal_meta(&tid, None, Some(Some(label)))?;
            } else {
                client.spaces_edit(&[Edit::Tab {
                    id: raw.to_owned(),
                    edit: TabEdit::Rename { name: Some(label) },
                }])?;
            }
            Ok(json!({}))
        }
        ApiMethod::WorkspaceRename => {
            let ws = params["workspace_id"].as_str().ok_or(Error::UnknownChat)?;
            let label = params["label"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(Error::Response)?
                .to_owned();
            let raw = ws
                .strip_prefix(WORKSPACE_PREFIX)
                .ok_or(Error::UnknownChat)?;
            client.spaces_edit(&[Edit::RenameWorkspace {
                id: raw.to_owned(),
                label,
            }])?;
            Ok(json!({}))
        }
        ApiMethod::PaneClose => {
            let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
            let id = parse_terminal_pane(pane)?;
            screen::evict(&id);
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
                screen::evict(&id);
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
                labels: BTreeMap::new(),
                cwd: "/repo/app".to_owned(),
                argv: Vec::new(),
                env: Vec::new(),
                cols: 80,
                rows: 24,
                title: Some("zsh".to_owned()),
                foreground: None,
                reporter: None,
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
    fn encodes_phone_and_legacy_terminal_keys_and_bracketed_paste() {
        let mut emu = sheprd_terminal::Emulator::new(Size::new(80, 24).unwrap(), 100);
        assert_eq!(
            emu.encode(&screen::parse_key_event("enter").unwrap()),
            b"\r"
        );
        assert_eq!(
            emu.encode(&screen::parse_key_event("Enter").unwrap()),
            b"\r"
        );
        assert_eq!(
            emu.encode(&screen::parse_key_event("ctrl+c").unwrap()),
            b"\x03"
        );
        assert_eq!(
            emu.encode(&screen::parse_key_event("C-c").unwrap()),
            b"\x03"
        );
        assert_eq!(
            emu.encode(&screen::parse_key_event("up").unwrap()),
            b"\x1b[A"
        );
        assert_eq!(
            emu.encode(&screen::parse_key_event("f5").unwrap()),
            b"\x1b[15~"
        );
        assert!(screen::parse_key_event("unknown-key").is_err());

        // Enable bracketed paste mode (?2004h) via live-sanitized scrollback
        // (preserving ?2004h while stripping DA1 queries) and verify Paste wraps text.
        let sanitized =
            sheprd_daemon::scrollback::sanitize_live_scrollback(b"\x1b[c\x1b[?2004hprompt$ ");
        emu.feed(&sanitized);
        assert_eq!(
            emu.encode(&sheprd_backend::ClientPaneInputEvent::Paste(
                "echo hi\n".to_owned()
            )),
            b"\x1b[200~echo hi\n\x1b[201~"
        );
        assert!(owns_params(&json!({ "workspace_id": "sheprd-ws:w1" })));
        assert!(owns_params(&json!({ "tab_id": "sheprd-tab:t1" })));
        assert!(owns_params(&json!({ "pane_id": "sheprd:sheprd-1" })));
    }

    #[test]
    fn emulator_screen_read_honors_scroll_since_and_recent() {
        let mut emu = sheprd_terminal::Emulator::new(Size::new(40, 4).unwrap(), 100);
        let mut lines = core::lines::Lines::default();
        for i in 1..=10 {
            let line = format!("line-{i}\r\n");
            lines.pushed(core::screen::feed(&mut emu, line.as_bytes()));
        }
        let scrolled = core::screen::read(&mut emu, &json!({"scroll": 3}), &lines);
        assert_eq!(scrolled["read"]["scroll"], 3);
        assert!(scrolled["read"]["history"].as_u64().unwrap() >= 3);
        let recent = core::screen::read(&mut emu, &json!({"source": "recent", "lines": 5}), &lines);
        assert!(recent["read"]["text"].as_str().unwrap().contains("line-10"));
    }
}
