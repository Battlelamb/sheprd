//! Builds [`ShareCatalog`] from a running [`SheprdWindow`] and persists a
//! bounded snapshot to `~/.local/state/sheprd/app/share-catalog.json` so the
//! macOS Share Extension opens instantly even before a live socket round trip
//! or when Sheprd is closed.

use crate::SheprdWindow;
use crate::control::protocol::share::{
    OptionChoice, ShareAgent, ShareCatalog, ShareChat, ShareHost, ShareProject, ShareWorktree,
};
use sheprd_chat_protocol::{
    Agent, AgentInfo, ConfigOption, HostAgents, OptionCategory, OptionKind,
};
use sheprd_client::ConnectTarget;
use sheprd_remote_control::app::labels as saved_labels;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// File name of the cached share catalog inside the app state directory.
pub(super) const CATALOG_FILE: &str = "share-catalog.json";
/// Folder where the macOS Share Extension stages offline dispatch jobs.
pub(super) const INBOX_DIR: &str = "share-inbox";
/// Folder where the macOS Share Extension stages screenshot files.
pub(super) const UPLOADS_DIR: &str = "share-uploads";
/// Maximum number of local root subdirectories listed as project suggestions.
const MAX_LOCAL_ROOT_PROJECTS: usize = 48;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn worktree_labels_cache() -> &'static Mutex<saved_labels::Snapshot> {
    static CACHE: OnceLock<Mutex<saved_labels::Snapshot>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(saved_labels::Snapshot::new()))
}

pub(super) fn cached_worktree_labels() -> saved_labels::Snapshot {
    worktree_labels_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub(super) fn store_worktree_labels(labels: saved_labels::Snapshot) {
    *worktree_labels_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = labels;
}

/// Loads saved worktree labels from the remote-control state directory.
/// Intended to run on a background thread so the UI thread never blocks on I/O.
pub(super) fn load_worktree_labels() -> saved_labels::Snapshot {
    crate::remote::state_dir()
        .ok()
        .map(|dir| saved_labels::load(&dir))
        .unwrap_or_default()
}

pub(super) fn build_catalog(
    view: &mut SheprdWindow,
    local_folders: &[String],
    worktree_labels: &saved_labels::Snapshot,
    cx: &mut gpui::Context<SheprdWindow>,
) -> ShareCatalog {
    let mut hosts = Vec::with_capacity(view.endpoints.len());
    let mut chats = Vec::new();
    let mut probe_ids = Vec::new();

    for index in 0..view.endpoints.len() {
        let endpoint = &view.endpoints[index];
        let host_id = endpoint.id.clone();
        let host_label = endpoint.label.clone();
        let target = endpoint.connection.target.clone();
        let kind = target_kind(&target).to_owned();
        let online = !target.is_remote() || endpoint.live.status.is_connected();

        let projects = collect_projects(view, index, &target, local_folders);
        let worktrees = collect_worktrees(view, index, &target, worktree_labels);

        let inventory = view.chats.agents.inventory_for(&host_id, &target).cloned();
        if inventory.is_none() && online {
            probe_ids.push(host_id.clone());
        }
        let host_key = crate::config::chat::host_key(&target);
        let allowed = view.config.chat.agents_for_host(host_key.as_deref());
        let agents = match inventory {
            Some(ref inv) => {
                let permitted = allowed.filter(&inv.agent_list());
                agents_from_inventory(inv, |agent| permitted.contains(&agent))
            }
            None => {
                let permitted = allowed.filter(Agent::ALL);
                let bare = HostAgents::from_agents(permitted);
                agents_from_inventory(&bare, |_| true)
            }
        };

        hosts.push(ShareHost {
            id: host_id,
            label: host_label,
            kind,
            online,
            projects,
            worktrees,
            agents,
        });
    }

    // Trigger background agent/model probes for any online host not yet cached.
    for host_id in probe_ids {
        view.probe_chat_agents_for(&host_id, false, cx);
    }

    // Collect open ACP chats across the currently attached panes.
    let selected_host = view.endpoints.get(view.selected_endpoint);
    let default_host_id = selected_host
        .map(|endpoint| endpoint.id.clone())
        .unwrap_or_else(|| crate::endpoint::LOCAL.to_owned());
    let default_host_label = selected_host
        .map(|endpoint| endpoint.label.clone())
        .unwrap_or_else(|| "Local".to_owned());

    for pane in view.chats.panes() {
        if !pane.available() {
            continue;
        }
        let pane_id = pane.target.pane_id.clone();
        let transcript = pane.session.transcript();
        let agent = (!transcript.agent.is_empty()).then(|| transcript.agent.clone());
        let title = transcript
            .entries
            .iter()
            .find_map(|entry| match &entry.kind {
                sheprd_chat_protocol::EntryKind::User { text, .. } => {
                    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
                    Some(line.chars().take(60).collect::<String>())
                }
                _ => None,
            })
            .or_else(|| agent.clone())
            .unwrap_or_else(|| "Chat".to_owned());
        let (host_id, host_label, workspace) =
            chat_owner(view, &pane_id, &default_host_id, &default_host_label);
        chats.push(ShareChat {
            host_id,
            host_label,
            pane_id,
            workspace,
            title,
            agent,
        });
    }

    ShareCatalog {
        hosts,
        chats,
        selected_host_id: view
            .endpoints
            .get(view.selected_endpoint)
            .map(|endpoint| endpoint.id.clone()),
        default_agent: view.chats.last_started.map(|agent| agent.name().to_owned()),
        updated_ms: now_ms(),
    }
}

fn target_kind(target: &ConnectTarget) -> &'static str {
    match target {
        ConnectTarget::Local | ConnectTarget::Session { .. } | ConnectTarget::Socket(_) => "local",
        ConnectTarget::Ssh { .. } => "ssh",
        #[cfg(feature = "cloud")]
        ConnectTarget::Cloud { .. } => "cloud",
        ConnectTarget::Wsl { .. } => "wsl",
        ConnectTarget::Demo { .. } => "demo",
    }
}

fn collect_worktrees(
    view: &SheprdWindow,
    index: usize,
    target: &ConnectTarget,
    worktree_labels: &saved_labels::Snapshot,
) -> Vec<ShareWorktree> {
    let pr_view = view.endpoint_pr_view(index);
    let mut worktrees = Vec::new();
    for workspace in view.sessions(index).workspaces() {
        if crate::browser::is_herdr_app(&workspace.id) {
            continue;
        }
        let (pr_number, pr_state) = pr_view
            .as_ref()
            .and_then(|pv| {
                let primary = crate::pull_request::session_workspace_input(workspace, &pv.origin);
                let fallback = crate::pull_request::session_workspace_fallback_input(
                    workspace,
                    &pv.origin,
                    primary.as_ref(),
                );
                let lookup = |input: &crate::pull_request::Input| {
                    match crate::pull_request::checkout_status(&view.menu.pr_cache, pv, input, None)
                    {
                        Some(crate::pull_request::CheckoutStatus::PullRequest(pr)) => Some(pr),
                        _ => None,
                    }
                };
                primary
                    .as_ref()
                    .and_then(lookup)
                    .or_else(|| fallback.as_ref().and_then(lookup))
            })
            .map_or((None, None), |pr| {
                let state = match pr.state {
                    crate::pull_request::State::Open => "open",
                    crate::pull_request::State::Merged => "merged",
                    crate::pull_request::State::Closed => "closed",
                    crate::pull_request::State::Unknown => "unknown",
                };
                (Some(pr.number), Some(state.to_owned()))
            });
        let repo_label = workspace
            .worktree
            .as_ref()
            .map(|tree| tree.label.clone())
            .filter(|label| !label.is_empty());
        let labels = labels_for_worktree(target, &workspace.cwd, worktree_labels);
        worktrees.push(ShareWorktree {
            id: workspace.id.clone(),
            label: workspace.label.clone(),
            branch: workspace.branch.clone(),
            cwd: workspace.cwd.clone(),
            repo_label,
            pr_number,
            pr_state,
            labels,
        });
    }
    worktrees
}

pub(super) fn labels_for_worktree(
    target: &ConnectTarget,
    cwd: &str,
    worktree_labels: &saved_labels::Snapshot,
) -> Vec<String> {
    let distro = match target {
        ConnectTarget::Local | ConnectTarget::Session { .. } | ConnectTarget::Socket(_) => Some(""),
        ConnectTarget::Wsl { distro, .. } => Some(distro.as_str()),
        _ => None,
    };
    distro
        .and_then(|distro| saved_labels::worktree_key(distro, cwd))
        .and_then(|key| worktree_labels.get(&key))
        .cloned()
        .unwrap_or_default()
}

fn collect_projects(
    view: &SheprdWindow,
    index: usize,
    target: &ConnectTarget,
    local_folders: &[String],
) -> Vec<ShareProject> {
    let mut seen_paths = HashSet::new();
    let mut seen_repos = HashSet::new();
    let mut projects = Vec::new();
    let sessions = view.sessions(index);
    let workspaces: Vec<&sheprd_session::Workspace> = sessions.workspaces().collect();

    // First pass: prefer main (non-linked) Git checkouts so linked worktrees
    // of the same repository don't appear as duplicate project entries.
    let ordered = workspaces
        .iter()
        .copied()
        .filter(|ws| ws.worktree.as_ref().is_none_or(|tree| !tree.linked))
        .chain(
            workspaces
                .iter()
                .copied()
                .filter(|ws| ws.worktree.as_ref().is_some_and(|tree| tree.linked)),
        );

    for workspace in ordered {
        let cwd = workspace.cwd.trim();
        if cwd.is_empty() {
            continue;
        }
        if let Some(tree) = workspace.worktree.as_ref().filter(|t| !t.key.is_empty())
            && !seen_repos.insert(tree.key.clone())
        {
            continue;
        }
        let path = cwd.to_owned();
        if !seen_paths.insert(path.clone()) {
            continue;
        }
        let name = workspace
            .worktree
            .as_ref()
            .map(|tree| tree.label.clone())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| folder_name(&path));
        projects.push(ShareProject {
            name,
            path,
            recent: true,
        });
    }

    if !target.is_remote() {
        for folder in local_folders {
            if projects.len() >= MAX_LOCAL_ROOT_PROJECTS {
                break;
            }
            if seen_paths.insert(folder.clone()) {
                projects.push(ShareProject {
                    name: folder_name(folder),
                    path: folder.clone(),
                    recent: false,
                });
            }
        }
    }
    projects
}

/// Scans standard local project parent directories (`~/code`, `~/projects`, …).
/// Intended to run on a background thread so the UI thread never blocks on I/O.
pub(super) fn scan_local_project_folders() -> Vec<String> {
    let Some(home) = crate::config::home().ok() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for candidate in ["code", "Code", "projects", "Projects", "src", "dev", "work"] {
        let root = home.join(candidate);
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let name = entry.file_name();
                let name_str = name.to_str()?;
                if name_str.starts_with('.') || !path.is_dir() {
                    return None;
                }
                Some(path)
            })
            .collect();
        children.sort();
        for child in children {
            if let Some(text) = child.to_str() {
                out.push(text.to_owned());
            }
            if out.len() >= MAX_LOCAL_ROOT_PROJECTS {
                return out;
            }
        }
    }
    out
}

fn folder_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_owned()
}

fn chat_owner(
    view: &SheprdWindow,
    pane_id: &str,
    default_host_id: &str,
    default_host_label: &str,
) -> (String, String, String) {
    for (index, endpoint) in view.endpoints.iter().enumerate() {
        let sessions = view.sessions(index);
        if let Some(workspace) = sessions.workspace(pane_id) {
            let label = if !workspace.label.is_empty() {
                workspace.label.clone()
            } else {
                folder_name(&workspace.cwd)
            };
            return (endpoint.id.clone(), endpoint.label.clone(), label);
        }
        if let Some(snapshot) = endpoint.live.snapshot.as_deref()
            && let Some(pane) = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id)
            && let Some(workspace) = snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == pane.workspace_id)
        {
            let label = if !workspace.label.is_empty() {
                workspace.label.clone()
            } else {
                pane.cwd
                    .as_deref()
                    .map(folder_name)
                    .unwrap_or_else(|| workspace.workspace_id.clone())
            };
            return (endpoint.id.clone(), endpoint.label.clone(), label);
        }
    }
    (
        default_host_id.to_owned(),
        default_host_label.to_owned(),
        "Workspace".to_owned(),
    )
}

fn agents_from_inventory(inventory: &HostAgents, allow: impl Fn(Agent) -> bool) -> Vec<ShareAgent> {
    inventory
        .agents
        .iter()
        .filter(|info| allow(info.agent))
        .map(agent_from_info)
        .collect()
}

fn agent_from_info(info: &AgentInfo) -> ShareAgent {
    let (models, model_option, default_model) = select_option(info, info.model_option());
    let (thought_levels, thought_option, default_thought) =
        select_option(info, info.thought_level_option());
    let mode_opt = info
        .options
        .iter()
        .find(|option| option.category == OptionCategory::Mode);
    let (modes, mode_option, default_mode) = if mode_opt.is_some() {
        select_option(info, mode_opt)
    } else if let Some(legacy) = &info.modes {
        let choices = legacy
            .available
            .iter()
            .map(|mode| OptionChoice {
                id: mode.id.clone(),
                name: mode.name.clone(),
                description: mode.description.clone(),
            })
            .collect();
        let picked = info
            .picked
            .as_ref()
            .and_then(|settings| settings.mode.clone())
            .filter(|id| legacy.available.iter().any(|mode| &mode.id == id))
            .or_else(|| Some(legacy.current.clone()));
        (choices, None, picked)
    } else {
        (Vec::new(), None, None)
    };
    ShareAgent {
        id: info.agent.name().to_owned(),
        name: info.agent.display_name().to_owned(),
        models,
        model_option,
        default_model,
        thought_levels,
        thought_option,
        default_thought,
        modes,
        mode_option,
        default_mode,
    }
}

fn select_option(
    info: &AgentInfo,
    option: Option<&ConfigOption>,
) -> (Vec<OptionChoice>, Option<String>, Option<String>) {
    let Some(option) = option else {
        return (Vec::new(), None, None);
    };
    let OptionKind::Select { choices, current } = &option.kind else {
        return (Vec::new(), None, None);
    };
    let listed: Vec<OptionChoice> = choices
        .iter()
        .map(|choice| OptionChoice {
            id: choice.id.clone(),
            name: choice.name.clone(),
            description: choice.description.clone(),
        })
        .collect();
    if listed.is_empty() {
        return (Vec::new(), None, None);
    }
    let default = info
        .picked_choice(&option.id)
        .filter(|id| choices.iter().any(|choice| choice.id == *id))
        .map(str::to_owned)
        .or_else(|| (!current.is_empty()).then(|| current.clone()));
    (listed, Some(option.id.clone()), default)
}

/// Writes `catalog` atomically to `<state_dir>/share-catalog.json` (mode 0600).
pub(super) fn persist_catalog(catalog: &ShareCatalog) {
    let Some(dir) = crate::preferences::state_dir() else {
        return;
    };
    persist_catalog_in(&dir, catalog);
}

pub(super) fn persist_catalog_in(dir: &Path, catalog: &ShareCatalog) {
    let Ok(bytes) = serde_json::to_vec(catalog) else {
        return;
    };
    let path = dir.join(CATALOG_FILE);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{CATALOG_FILE}.{}.{seq}.tmp", std::process::id()));
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if write_private_file(&tmp, &bytes).is_ok() {
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Removes staged screenshot files in `<state_dir>/share-uploads` older than `max_age`.
pub(super) fn prune_stale_uploads(max_age: Duration) {
    let Some(dir) = crate::preferences::state_dir() else {
        return;
    };
    prune_stale_uploads_in(&dir.join(UPLOADS_DIR), max_age);
}

pub(super) fn prune_stale_uploads_in(uploads_dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(uploads_dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age > max_age) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}
