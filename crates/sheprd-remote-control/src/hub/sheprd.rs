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
use sheprd_backend::{AgentStatus, Backend, Role, Size, SurfaceUpdate, Terminal, TerminalId};
use sheprd_chat_protocol::{Agent, ClientKind, ENDPOINT_ENV, EndpointId, TOKEN, thread::ThreadId};
use sheprd_client::herdr::worktree;
use sheprd_daemon::{
    client::{
        ConnectOptions, CreateChatRequest, DaemonClient, SheprdBackend, SpawnTerminalRequest,
        chat_run_state_to_agent_status, record_to_terminal_info,
    },
    paths::DaemonPaths,
    protocol::{BootPolicy, ChatRecord, StateSnapshot, TerminalRecord},
};
use sheprd_session::spaces::{Edit, TabEdit, Workspace as SpaceWorkspace};
use tokio::sync::watch;

use super::{
    ApiMethod, ChatRow as Chat, CreatedWorkspace, Error, Hub, Layout, Result,
    Terminal as LayoutTerminal, TerminalAgent, TerminalPane, Workspace, core,
    launcher::Continuation,
    layout::{MAX_CHATS, SHEPRD_UNLISTED, urgency},
    new_workspace::{Landing, NewWorkspace},
};

const DRAIN: Duration = Duration::from_millis(250);
const PENDING_SIZES: usize = 4;
const PANE_PREFIX: &str = "sheprd:";
const CHAT_PANE_PREFIX: &str = "sheprd:chat:";
const CHAT_TAB_PREFIX: &str = "sheprd-tab:chat:";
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

pub(crate) fn is_workspace(id: &str) -> bool {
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

fn terminal_chat_endpoint(
    rec: &TerminalRecord,
    info: &sheprd_backend::TerminalInfo,
) -> Option<EndpointId> {
    if let Some(endpoint) = sheprd_core_client::convert::chat_endpoint(info) {
        return Some(endpoint);
    }
    if info.foreground.is_some() {
        return None;
    }
    let endpoint = info.labels.get(TOKEN)?.parse::<EndpointId>().ok()?;
    let program = rec
        .argv
        .first()
        .and_then(|arg| Path::new(arg).file_name())
        .and_then(|name| name.to_str())
        .map(|name| name.strip_suffix(".exe").unwrap_or(name));
    matches!(program, Some("sheprd-acp" | "herdr-acp")).then_some(endpoint)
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
    let boot = snapshot.boot_id.as_str().to_owned();
    let mut endpoints: HashSet<EndpointId> = HashSet::new();
    let mut working = 0usize;

    for chat in snapshot.chats.iter().filter(|c| !c.archived) {
        if endpoints.len() >= MAX_CHATS || !endpoints.insert(chat.endpoint_id.clone()) {
            continue;
        }
        let status = chat_run_state_to_agent_status(chat.run_state);
        if status == AgentStatus::Working {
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
        let tab = format!("{CHAT_TAB_PREFIX}{}", chat.thread_id);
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

    let tab_placements: HashMap<&TerminalId, (&str, &str)> = snapshot
        .spaces
        .tabs()
        .iter()
        .flat_map(|tab| {
            tab.panes
                .terminals()
                .into_iter()
                .map(move |id| (id, (tab.workspace_id.as_str(), tab.id.as_str())))
        })
        .collect();

    let mut shell_terms: HashMap<&TerminalId, (&TerminalRecord, sheprd_backend::TerminalInfo)> =
        HashMap::new();
    for rec in snapshot.terminals.iter().filter(|t| !t.closed) {
        let info = record_to_terminal_info(rec);
        if let Some(endpoint) = terminal_chat_endpoint(rec, &info) {
            if endpoints.len() >= MAX_CHATS || !endpoints.insert(endpoint.clone()) {
                continue;
            }
            if info.agent == AgentStatus::Working {
                working += 1;
            }
            let placed = tab_placements.get(&rec.id).copied();
            let ws_id = placed.map(|(ws, _)| ws).or(rec.workspace_id.as_deref());
            let idx = ensure_workspace(&mut workspaces, &by_id, &mut unlisted_idx, ws_id, &rec.cwd);
            let pane = format!("{PANE_PREFIX}{}", rec.id.as_str());
            let tab = placed.map_or_else(
                || format!("{TAB_PREFIX}{}", rec.id.as_str()),
                |(_, tab_id)| format!("{TAB_PREFIX}{tab_id}"),
            );
            let title = rec
                .label
                .clone()
                .or_else(|| rec.title.clone())
                .unwrap_or_default();
            workspaces[idx].chats.push(Chat {
                pane,
                tab,
                endpoint,
                agent: info.reporter,
                named: !title.trim().is_empty(),
                title,
                status: info.agent,
            });
            continue;
        }
        if info.agent == AgentStatus::Working {
            working += 1;
        }
        shell_terms.insert(&rec.id, (rec, info));
    }

    let mut placed_terminals: HashSet<TerminalId> = HashSet::new();

    for tab in snapshot.spaces.tabs() {
        let mut panes = Vec::new();
        let mut agents = Vec::new();
        let mut first_cwd = None;
        for id in tab.panes.terminals() {
            if let Some((rec, info)) = shell_terms.get(id) {
                placed_terminals.insert(rec.id.clone());
                if first_cwd.is_none() && !rec.cwd.is_empty() {
                    first_cwd = Some(rec.cwd.clone());
                }
                let pane_id = format!("{PANE_PREFIX}{}", rec.id.as_str());
                if info.agent != AgentStatus::Unknown {
                    agents.push(TerminalAgent {
                        boot: boot.clone(),
                        name: info.reporter.clone(),
                        status: info.agent,
                        pane: pane_id.clone(),
                        title: rec.title.clone(),
                        changed_ms: None,
                    });
                }
                panes.push(TerminalPane {
                    pane: pane_id,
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
        let agent = agents
            .iter()
            .max_by_key(|agent| urgency(agent.status))
            .cloned();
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
            agent,
            agents,
            convert: None,
        });
    }

    for rec in snapshot.terminals.iter().filter(|t| !t.closed) {
        if placed_terminals.contains(&rec.id) {
            continue;
        }
        let Some((_, info)) = shell_terms.get(&rec.id) else {
            continue;
        };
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
        let agent = (info.agent != AgentStatus::Unknown).then(|| TerminalAgent {
            boot: boot.clone(),
            name: info.reporter.clone(),
            status: info.agent,
            pane: pane_id.clone(),
            title: rec.title.clone(),
            changed_ms: None,
        });
        let agents = agent.iter().cloned().collect();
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
            agent,
            agents,
            convert: None,
        });
    }

    Layout {
        connected: true,
        boot,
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
        let hold_client = client.clone();
        let hold_id = id.clone();
        if thread::Builder::new()
            .name("sheprd-phone-size".into())
            .spawn(move || {
                drain_hold(terminal, &pending, &stopping);
                running.store(false, Ordering::Release);
                release_hold_size(&hold_client, &hold_id);
            })
            .is_err()
        {
            release_hold_size(&client, &id);
            return Err(Error::NotConnected);
        }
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

pub(super) fn parse_terminal_pane(pane: &str) -> Result<TerminalId> {
    pane.strip_prefix(PANE_PREFIX)
        .filter(|rest| !rest.starts_with("chat:"))
        .and_then(|id| TerminalId::new(id).ok())
        .ok_or(Error::UnknownChat)
}

fn parse_chat_pane(pane: &str) -> Option<ThreadId> {
    pane.strip_prefix(CHAT_PANE_PREFIX)
        .and_then(|raw| raw.parse::<ThreadId>().ok())
}

fn parse_chat_tab(tab: &str) -> Option<ThreadId> {
    tab.strip_prefix(CHAT_TAB_PREFIX)
        .and_then(|raw| raw.parse::<ThreadId>().ok())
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
            let spawn = landing_spawn_args(landing)?;
            let term = client.spawn_terminal(SpawnTerminalRequest {
                workspace_id: Some(ws_id.clone()),
                cwd: target_cwd,
                argv: spawn.argv,
                env: spawn.env,
                cols: 80,
                rows: 24,
                boot_policy: BootPolicy::Shell,
                label: new.title.map(str::to_owned),
                labels: spawn.labels,
            })?;
            format!("{PANE_PREFIX}{}", term.id.as_str())
        }
    };
    Ok(CreatedWorkspace {
        workspace: format!("{WORKSPACE_PREFIX}{ws_id}"),
        pane,
    })
}

#[derive(Default)]
struct LandingSpawn {
    argv: Vec<String>,
    env: Vec<(String, String)>,
    labels: BTreeMap<String, String>,
}

fn landing_spawn_args(landing: &Landing) -> Result<LandingSpawn> {
    match landing {
        Landing::Agent(kind) => Ok(LandingSpawn {
            argv: kind.start_argv(None),
            ..Default::default()
        }),
        Landing::T3 { .. } => {
            let endpoint = EndpointId::random().to_string();
            let argv = landing
                .chat_argv(&endpoint)
                .ok_or(Error::BackendUnavailable(
                    sheprd_backend::WorktreeBackend::T3,
                ))?;
            let mut labels = BTreeMap::new();
            labels.insert(TOKEN.to_owned(), endpoint.clone());
            Ok(LandingSpawn {
                argv,
                env: vec![(ENDPOINT_ENV.to_owned(), endpoint)],
                labels,
            })
        }
        Landing::Shell | Landing::Chat(_, _) => Ok(LandingSpawn::default()),
    }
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
            if let Some(thread_id) = parse_chat_pane(pane) {
                client.delete_chat(thread_id)?;
                return Ok(json!({}));
            }
            let id = parse_terminal_pane(pane)?;
            screen::evict(&id);
            client.kill_terminal(&id)?;
            Ok(json!({}))
        }
        ApiMethod::TabClose => {
            let tab = params["tab_id"].as_str().ok_or(Error::UnknownChat)?;
            if let Some(thread_id) = parse_chat_tab(tab) {
                client.delete_chat(thread_id)?;
                return Ok(json!({}));
            }
            let mut ids: Vec<TerminalId> = layout
                .workspaces
                .iter()
                .flat_map(|ws| ws.terminals.iter())
                .filter(|t| t.tab == tab)
                .flat_map(|t| t.panes.iter())
                .filter_map(|p| parse_terminal_pane(&p.pane).ok())
                .collect();
            let mut chats: Vec<ThreadId> = Vec::new();
            for chat in layout
                .workspaces
                .iter()
                .flat_map(|ws| ws.chats.iter())
                .filter(|c| c.tab == tab)
            {
                if let Some(thread_id) = parse_chat_pane(&chat.pane) {
                    chats.push(thread_id);
                } else if let Ok(tid) = parse_terminal_pane(&chat.pane) {
                    ids.push(tid);
                }
            }
            let raw_tab = tab.strip_prefix(TAB_PREFIX);
            if ids.is_empty()
                && chats.is_empty()
                && let Some(tid) = raw_tab
                    .and_then(|raw| TerminalId::new(raw).ok())
                    .filter(TerminalId::is_sheprd)
            {
                ids.push(tid);
            }
            if ids.is_empty() && chats.is_empty() {
                return Err(Error::UnknownChat);
            }
            for id in ids {
                screen::evict(&id);
                client.kill_terminal(&id)?;
            }
            for thread_id in chats {
                client.delete_chat(thread_id)?;
            }
            if let Some(raw) = raw_tab
                && !TerminalId::new(raw).ok().is_some_and(|t| t.is_sheprd())
            {
                let _ = client.spaces_edit(&[Edit::CloseTab { id: raw.to_owned() }]);
            }
            Ok(json!({}))
        }
        ApiMethod::WorkspaceClose => {
            let ws = params["workspace_id"].as_str().ok_or(Error::UnknownChat)?;
            if !is_workspace(ws) {
                return Err(Error::UnknownChat);
            }
            let snapshot = client.list_state()?;
            let (term_ids, chat_ids, forget_ws) = workspace_close_targets(&snapshot, ws);
            for id in term_ids {
                screen::evict(&id);
                client.kill_terminal(&id)?;
            }
            for thread_id in chat_ids {
                client.delete_chat(thread_id)?;
            }
            if let Some(ws_id) = forget_ws {
                client.spaces_edit(&[Edit::ForgetWorkspace { id: ws_id }])?;
            }
            Ok(json!({}))
        }
        _ => Err(Error::Response),
    }
}

/// Computes the terminals to kill, chats to delete, and optional kept workspace
/// id to forget when closing `ws`. A terminal placed in a shared `Spaces` tab
/// follows that tab's current `workspace_id`, so moving a tab from workspace A
/// to B never causes closing A to kill the moved terminal.
fn workspace_close_targets(
    snapshot: &StateSnapshot,
    ws: &str,
) -> (Vec<TerminalId>, Vec<ThreadId>, Option<String>) {
    let raw_ws = raw_workspace_id(ws);
    let kept_ids: HashSet<&str> = snapshot
        .spaces
        .workspaces()
        .iter()
        .map(|w| w.id.as_str())
        .collect();
    let placed_tab_ws: HashMap<&TerminalId, &str> = snapshot
        .spaces
        .tabs()
        .iter()
        .flat_map(|tab| {
            tab.panes
                .terminals()
                .into_iter()
                .map(move |id| (id, tab.workspace_id.as_str()))
        })
        .collect();

    let term_ids: Vec<TerminalId> = snapshot
        .terminals
        .iter()
        .filter(|t| !t.closed)
        .filter(|rec| {
            let effective_ws = placed_tab_ws
                .get(&rec.id)
                .copied()
                .or(rec.workspace_id.as_deref());
            match raw_ws.as_deref() {
                Some(ws_id) => effective_ws == Some(ws_id),
                None => !effective_ws.is_some_and(|id| kept_ids.contains(id)),
            }
        })
        .map(|rec| rec.id.clone())
        .collect();

    let chat_ids: Vec<ThreadId> = snapshot
        .chats
        .iter()
        .filter(|c| !c.archived)
        .filter(|c| match raw_ws.as_deref() {
            Some(ws_id) => c.workspace_id.as_deref() == Some(ws_id),
            None => !c
                .workspace_id
                .as_deref()
                .is_some_and(|id| kept_ids.contains(id)),
        })
        .map(|c| c.thread_id)
        .collect();

    let forget_ws = raw_ws.filter(|ws_id| kept_ids.contains(ws_id.as_str()));
    (term_ids, chat_ids, forget_ws)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
