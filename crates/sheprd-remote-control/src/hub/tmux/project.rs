//! What a phone lists of the managed tmux terminals: each chat where it
//! runs, and every other terminal in the desktop's saved tab, or else in
//! the workspace its labels name, a phone's new one until Sheprd keeps it
//! included, as Herdr 2's are.

use super::UNLISTED;
use crate::hub::{
    ChatRow, Layout, Terminal, TerminalAgent, TerminalPane, Workspace, core,
    layout::{MAX_CHATS, urgency},
    sessions,
};
use sheprd_backend::{AgentStatus, RunState, TerminalId, TerminalInfo};
use sheprd_session::SavedTabs;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The most terminals listed besides chats: each listed one may be read
/// for its row's preview.
pub(super) const MAX_TERMINALS: usize = 256;
/// The boot a tmux layout, and the agents in it, carry.
pub(super) const BOOT: &str = "tmux";

pub(super) fn project(
    records: Vec<TerminalInfo>,
    saved: Option<(&SavedTabs, &str)>,
    named: &BTreeMap<String, String>,
) -> Layout {
    let (file, scope) = saved.unzip();
    let tabs = core::tmux_tabs(file, scope, named);
    // Where each saved terminal is: its tab's workspace, the tab, and the
    // name the user gave it.
    let placements: HashMap<&TerminalId, (&str, &str, Option<&String>)> = tabs
        .iter()
        .flat_map(|tab| {
            tab.panes
                .iter()
                .map(|(id, name)| (id, (tab.workspace.as_str(), tab.id.as_str(), name.as_ref())))
        })
        .collect();
    let mut layout = Layout::default();
    let mut endpoints = HashSet::new();
    let mut shells = Vec::new();
    for info in records {
        if info.state != RunState::Running || !info.id.is_tmux() {
            continue;
        }
        let Some(endpoint) = sheprd_core_client::convert::chat_endpoint(&info) else {
            if shells.len() < MAX_TERMINALS {
                shells.push(info);
            }
            continue;
        };
        if endpoints.len() >= MAX_CHATS || !endpoints.insert(endpoint.clone()) {
            continue;
        }
        let placed = placements.get(&info.id).copied();
        let workspace = placed.map_or_else(|| labelled(&info), |(w, _, _)| w.to_owned());
        let name = placed.map(|(_, _, name)| name);
        let pane = crate::control::favorites::tmux_pane(info.id.as_str());
        // In its saved tab, as a Herdr 2 chat is, so a phone's rename of it
        // reaches that tab; a chat no tab holds is its own.
        let tab = placed.map_or_else(|| pane.clone(), |(_, tab, _)| tab.to_owned());
        let title = name
            .flatten()
            .map(String::as_str)
            .or(info.title.as_deref())
            .or(info.name.as_deref())
            .and_then(sheprd_client::text::caption);
        layout.working += usize::from(info.agent == AgentStatus::Working);
        row(&mut layout, saved, &workspace, &info)
            .chats
            .push(ChatRow {
                tab,
                pane,
                endpoint,
                agent: info.reporter,
                named: title.is_some(),
                title: title.unwrap_or_default().to_owned(),
                status: info.agent,
            });
    }
    layout.working += shells
        .iter()
        .filter(|info| info.agent == AgentStatus::Working)
        .count();
    let mut listed = HashSet::new();
    for tab in &tabs {
        let members: Vec<_> = tab
            .panes
            .iter()
            .filter_map(|(id, name)| {
                let info = shells.iter().find(|info| info.id == *id)?;
                listed.insert(id.clone());
                Some((info, name.as_deref()))
            })
            .collect();
        let Some(first) = members.first().map(|(info, _)| *info) else {
            continue;
        };
        let mut terminal = terminal(&tab.id, &tab.label, &members, tab.active.as_ref());
        terminal.zoomed = tab.zoomed;
        row(&mut layout, saved, &tab.workspace, first)
            .terminals
            .push(terminal);
    }
    // Not in a saved tab yet, as one a phone just opened: where its labels
    // say, in a tab of its own.
    for info in shells.iter().filter(|info| !listed.contains(&info.id)) {
        let pane = crate::control::favorites::tmux_pane(info.id.as_str());
        let terminal = terminal(&pane, "", &[(info, None)], None);
        row(&mut layout, saved, &labelled(info), info)
            .terminals
            .push(terminal);
    }
    if !layout.workspaces.is_empty() {
        layout.connected = true;
        BOOT.clone_into(&mut layout.boot);
    }
    layout
}

/// The workspace a terminal's labels name, a phone's new one included,
/// else the tmux group.
fn labelled(info: &TerminalInfo) -> String {
    if let Some(cwd) = sheprd_session::new_workspace(&info.labels) {
        return super::create::new_workspace_id(cwd);
    }
    sheprd_session::labelled_workspace(&info.labels)
        .map(|w| sessions::join_id(w.session, w.id))
        .unwrap_or_else(|| UNLISTED.to_owned())
}

/// What a phone's new workspace, which `info` was started for, is named
/// until Sheprd keeps it: the name the person gave, else its folder's.
fn new_workspace(info: &TerminalInfo) -> Option<(String, String)> {
    let cwd = sheprd_session::new_workspace(&info.labels)?;
    let label = sheprd_session::new_workspace_title(&info.labels)
        .or_else(|| std::path::Path::new(cwd).file_name()?.to_str())
        .unwrap_or(cwd);
    Some((label.to_owned(), cwd.to_owned()))
}

/// The row for `workspace`, added with its saved name and folder, else
/// named for tmux in `info`'s folder.
fn row<'a>(
    layout: &'a mut Layout,
    saved: Option<(&SavedTabs, &str)>,
    workspace: &str,
    info: &TerminalInfo,
) -> &'a mut Workspace {
    if let Some(index) = layout.workspaces.iter().position(|w| w.id == workspace) {
        return &mut layout.workspaces[index];
    }
    let kept = saved
        .and_then(|(tabs, scope)| tabs.workspaces(scope).find(|w| w.id == workspace))
        .map(|w| (w.label.clone(), w.cwd.clone()))
        .or_else(|| new_workspace(info).filter(|_| super::is_new_workspace(workspace)));
    let (label, folder) = kept.unzip();
    layout.workspaces.push_mut(Workspace {
        label: label.unwrap_or_else(|| "tmux".to_owned()),
        cwd: folder.or_else(|| cwd(info)).unwrap_or_default(),
        id: workspace.to_owned(),
        branch: None,
        worktree: None,
        session: None,
        chats: Vec::new(),
        terminals: Vec::new(),
    })
}

fn cwd(info: &TerminalInfo) -> Option<String> {
    info.cwd
        .as_ref()
        .and_then(|path| path.to_str())
        .map(str::to_owned)
}

/// A terminal tab of `members` with their saved names, labelled `label`
/// unless that is blank; `active` is focused, else the first.
fn terminal(
    tab: &str,
    label: &str,
    members: &[(&TerminalInfo, Option<&str>)],
    active: Option<&TerminalId>,
) -> Terminal {
    let active = active.filter(|id| members.iter().any(|(info, _)| info.id == **id));
    let panes: Vec<TerminalPane> = members
        .iter()
        .enumerate()
        .map(|(index, (info, name))| TerminalPane {
            pane: crate::control::favorites::tmux_pane(info.id.as_str()),
            label: name
                .map(str::to_owned)
                .or_else(|| info.name.clone())
                .or_else(|| info.title.clone()),
            cwd: cwd(info),
            focused: active.map_or(index == 0, |id| info.id == *id),
            job: None,
        })
        .collect();
    let agents: Vec<TerminalAgent> = members
        .iter()
        .filter(|(info, _)| info.agent != AgentStatus::Unknown)
        .map(|(info, _)| TerminalAgent {
            boot: BOOT.to_owned(),
            name: info.reporter.clone(),
            status: info.agent,
            pane: crate::control::favorites::tmux_pane(info.id.as_str()),
            title: info.title.clone(),
            changed_ms: None,
        })
        .collect();
    let label = Some(label)
        .filter(|label| !label.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| panes.first().and_then(|pane| pane.label.clone()))
        .unwrap_or_else(|| "Terminal".to_owned());
    Terminal {
        tab: tab.to_owned(),
        label,
        cwd: panes.first().and_then(|pane| pane.cwd.clone()),
        agent: agents
            .iter()
            .max_by_key(|agent| urgency(agent.status))
            .cloned(),
        agents,
        panes,
        zoomed: false,
        // tmux reports no agent status: whether the agent is idle is read
        // from its own record when the phone asks for the move.
        convert: members.iter().find_map(|(info, _)| {
            let agent = sheprd_core_client::convert::movable_in_tmux(info).ok()?;
            Some((
                crate::control::favorites::tmux_pane(info.id.as_str()),
                agent,
            ))
        }),
    }
}
