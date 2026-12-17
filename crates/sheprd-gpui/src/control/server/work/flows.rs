//! The work flows that end in a dialog of the app's own: restoring a
//! checkpoint, running a worktree script, teleporting, and fanning out. Each
//! opens the flow as the caller's workspace menu would, already pointed at
//! the caller's checkout, and leaves the consequential step to the user:
//! restoring, moving, launching, and trusting a script all wait for them.
use super::{Source, find, repository, selected_workspace};
use crate::{
    SheprdWindow,
    control::protocol::{
        ErrorCode, Response,
        work::{FanOutRequest, Script},
    },
    dialog_input::DialogInput,
    menu::Page,
    teleport::AgentKind,
    worktree_scripts::{Launch, ScriptKind},
};
use gpui::{App, Context, Point, Window};

impl From<Script> for ScriptKind {
    fn from(script: Script) -> Self {
        match script {
            Script::Setup => Self::Setup,
            Script::Run => Self::Run,
            Script::Archive => Self::Archive,
        }
    }
}

fn invalid(message: impl Into<String>) -> Response {
    Response::error(ErrorCode::InvalidRequest, message)
}

/// Brings the window forward, where the user confirms. Deferred: activating
/// a window updates it, which cannot happen inside this update.
pub(in crate::control::server) fn bring_forward(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.activate(true);
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    });
}

/// Opens the caller's workspace menu, the way every flow here starts.
fn open_menu<'a>(
    view: &mut SheprdWindow,
    caller: impl Into<Source<'a>>,
    window: &mut Window,
    cx: &mut Context<SheprdWindow>,
) -> Result<String, Response> {
    let workspace = selected_workspace(view, caller)?;
    view.open_workspace_menu(&workspace, Point::default(), window, cx);
    if view.menu.page != Some(Page::Workspace) {
        return Err(Response::error(
            ErrorCode::Failed,
            "The workspace's menu did not open",
        ));
    }
    Ok(workspace)
}

/// The caller's workspace when it is one the app keeps for Herdr 2: on the
/// window's selected host, else a refusal, as dialogs act there alone.
/// `None` when the caller is in no such workspace.
fn kept_workspace<'a>(
    view: &SheprdWindow,
    caller: impl Into<Source<'a>>,
) -> Option<Result<String, Response>> {
    let caller = caller.into();
    let found = find(view, caller).ok()?;
    found
        .herdr
        .is_none()
        .then(|| selected_workspace(view, caller))
}

/// Opens the menu of the kept workspace `id`, as [`open_menu`] does a
/// Herdr 1 workspace's.
fn open_kept_menu(
    view: &mut SheprdWindow,
    id: &str,
    window: &mut Window,
    cx: &mut Context<SheprdWindow>,
) -> Result<String, Response> {
    view.open_kept_workspace_menu(id, Point::default(), window, cx);
    if view.menu.page != Some(Page::Workspace) {
        return Err(Response::error(
            ErrorCode::Failed,
            "The workspace's menu did not open",
        ));
    }
    Ok(id.to_owned())
}

/// What the caller's workspace is checked out on, for messages.
fn branch<'a>(view: &SheprdWindow, caller: impl Into<Source<'a>>) -> String {
    find(view, caller)
        .ok()
        .and_then(|found| found.workspace.branch)
        .unwrap_or_else(|| "the checkout".to_owned())
}

pub(super) fn restore<'a>(
    view: &mut SheprdWindow,
    caller: impl Into<Source<'a>>,
    id: Option<String>,
    window: &mut Window,
    cx: &mut Context<SheprdWindow>,
) -> Response {
    let caller = caller.into();
    if id
        .as_deref()
        .is_some_and(|id| !crate::checkpoint::valid_id(id))
    {
        return invalid("Checkpoint IDs are the digits `sheprd checkpoint list` prints");
    }
    if let Err(response) = open_menu(view, caller, window, cx) {
        return response;
    }
    if view.checkpoint_checkout().is_none() {
        view.dismiss_menu(window, cx);
        return invalid(
            "Checkpoints need a Git checkout on a branch, on this machine or an SSH host",
        );
    }
    let branch = branch(view, caller);
    view.open_checkpoints(window, cx);
    bring_forward(window, cx);
    match id {
        Some(id) => {
            view.checkpoints.want(id.clone());
            Response::done(format!(
                "Opened the checkpoints of {branch}, asking to select {id}; confirm the restore in Sheprd (the dialog says if {id} is not there)"
            ))
        }
        None => Response::done(format!(
            "Opened the checkpoints of {branch}; choose one and confirm the restore in Sheprd"
        )),
    }
}

pub(super) fn script<'a>(
    view: &mut SheprdWindow,
    caller: impl Into<Source<'a>>,
    kind: Script,
    cx: &mut Context<SheprdWindow>,
) -> Response {
    let kind = ScriptKind::from(kind);
    if kind == ScriptKind::Archive {
        return Response::error(
            ErrorCode::Unsupported,
            "The archive script runs when a worktree is removed; remove it from its workspace menu in Sheprd",
        );
    }
    let launch = match launch(view, caller, kind) {
        Ok(launch) => launch,
        Err(response) => return response,
    };
    let repo = launch.repo.clone();
    match view.start_worktree_script(launch, cx) {
        Ok(()) => Response::done(format!(
            "Starting the {} script of {repo} in a new tab; Sheprd asks first about a script it has not seen",
            kind.name()
        )),
        Err(crate::Error::WorktreeScripts(crate::worktree_scripts::Error::Busy)) => {
            Response::error(ErrorCode::Busy, "Another worktree script is still starting")
        }
        Err(error) => Response::error(ErrorCode::Failed, crate::checkpoint::describe(&error)),
    }
}

/// The script job for the caller's workspace, built as its menu builds one.
fn launch<'a>(
    view: &SheprdWindow,
    caller: impl Into<Source<'a>>,
    kind: ScriptKind,
) -> Result<Launch, Response> {
    let caller = caller.into();
    selected_workspace(view, caller)?;
    let found = find(view, caller)?;
    let Some(tree) = &found.workspace.worktree else {
        return Err(invalid(crate::worktree_scripts::Error::NotGit.to_string()));
    };
    // The menu offers the setup script on linked worktrees alone.
    if kind == ScriptKind::Setup && !tree.linked {
        return Err(invalid(
            "The setup script runs in linked worktrees, not the main checkout",
        ));
    }
    let endpoint = &view.endpoints[view.selected_endpoint];
    Ok(Launch {
        kind,
        endpoint: (view.selection_epoch, endpoint.generation),
        endpoint_id: endpoint.id.clone(),
        boot: found
            .herdr
            .as_ref()
            .map(|herdr| herdr.snapshot.boot_id.clone())
            .unwrap_or_default(),
        workspace: found.workspace.id.clone(),
        repo: tree.label.clone(),
        repo_key: tree.key.clone(),
        checkout: found
            .herdr
            .is_none()
            .then(|| crate::worktree_scripts::Checkout {
                path: found.workspace.cwd.clone(),
                root: None,
            }),
        force: false,
        requested: true,
        focus: true,
    })
}

/// The endpoint `host` names among `hosts` (ID, label): an exact ID, else
/// one label, ignoring case.
pub(super) fn pick_host<'a>(
    hosts: impl IntoIterator<Item = (&'a str, &'a str)> + Clone,
    host: &str,
) -> Result<(&'a str, &'a str), Response> {
    if let Some(found) = hosts.clone().into_iter().find(|(id, _)| *id == host) {
        return Ok(found);
    }
    let mut labelled = hosts
        .clone()
        .into_iter()
        .filter(|(_, label)| label.eq_ignore_ascii_case(host));
    match (labelled.next(), labelled.next()) {
        (Some(found), None) => Ok(found),
        (Some(_), Some(_)) => Err(invalid(format!(
            "Several hosts are labelled {host}; name one by its ID"
        ))),
        (None, _) => {
            let known: Vec<_> = hosts
                .into_iter()
                .map(|(id, label)| format!("{label} ({id})"))
                .collect();
            Err(super::not_found(format!(
                "No host is named {host}; the window has {}",
                known.join(", ")
            )))
        }
    }
}

pub(super) fn teleport<'a>(
    view: &mut SheprdWindow,
    caller: impl Into<Source<'a>>,
    host: &str,
    window: &mut Window,
    cx: &mut Context<SheprdWindow>,
) -> Response {
    let caller = caller.into();
    let hosts: Vec<(&str, &str)> = view
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.id.as_str(), endpoint.label.as_str()))
        .collect();
    let (id, label) = match pick_host(hosts.iter().copied(), host) {
        Ok((id, label)) => (id.to_owned(), label.to_owned()),
        Err(response) => return response,
    };
    if id == view.endpoints[view.selected_endpoint].id {
        return invalid(format!("The worktree is already on {label}"));
    }
    // A workspace the app keeps for Herdr 2 has its own menu, and no
    // Herdr 1 state to find it by.
    let opened = match kept_workspace(view, caller) {
        Some(kept) => kept.and_then(|id| open_kept_menu(view, &id, window, cx)),
        None => open_menu(view, caller, window, cx),
    };
    let workspace = match opened {
        Ok(workspace) => workspace,
        Err(response) => return response,
    };
    if !view.can_teleport() {
        view.dismiss_menu(window, cx);
        return invalid(
            "Teleport moves a linked worktree, from Linux or macOS, off a host it can script, while no other move runs",
        );
    }
    let branch = view
        .sessions(view.selected_endpoint)
        .core
        .as_ref()
        .and_then(|core| core.workspace(&workspace)?.branch.clone())
        .unwrap_or_else(|| branch(view, caller));
    view.open_teleport(window, cx);
    let Some(teleport) = view
        .teleport
        .as_mut()
        .filter(|teleport| teleport.offers(&id))
    else {
        view.dismiss_menu(window, cx);
        return invalid(format!(
            "Teleport cannot move work to {label}: it is disabled, the same machine, or not reachable by script"
        ));
    };
    teleport.review_from_command(&id);
    cx.notify();
    bring_forward(window, cx);
    Response::done(format!(
        "Reviewing the move of {branch} to {label}; confirm in Sheprd with F6 then Enter"
    ))
}

/// An agent kind by the name Herdr reports, ignoring case.
pub(super) fn agent_kind(name: &str) -> Option<AgentKind> {
    let name = name.to_ascii_lowercase();
    AgentKind::parse(&name).or((name == "antigravity").then_some(AgentKind::Antigravity))
}

/// The agents asked for, merged by kind in the order first named.
pub(super) fn agents(asked: &[(String, u8)]) -> Result<Vec<(AgentKind, usize)>, Response> {
    let mut agents: Vec<(AgentKind, usize)> = Vec::new();
    for (name, count) in asked {
        let Some(kind) = agent_kind(name) else {
            let known: Vec<_> = AgentKind::ALL.iter().map(|kind| kind.name()).collect();
            return Err(invalid(format!(
                "No agent is named {name}; known agents: {}",
                known.join(", ")
            )));
        };
        match agents.iter_mut().find(|(picked, _)| *picked == kind) {
            Some((_, total)) => *total += usize::from(*count),
            None => agents.push((kind, usize::from(*count))),
        }
    }
    let total: usize = agents.iter().map(|(_, count)| count).sum();
    if total > crate::fan_out::MAX_LANES {
        return Err(invalid(format!(
            "A fan-out runs at most {} agents",
            crate::fan_out::MAX_LANES
        )));
    }
    Ok(agents)
}

/// The prompt as the dialog's one-line field holds it.
pub(super) fn prompt_text(prompt: &str) -> String {
    prompt
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !crate::notifications::unsafe_char(*c))
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(super) fn fan_out<'a>(
    view: &mut SheprdWindow,
    caller: impl Into<Source<'a>>,
    request: FanOutRequest,
    window: &mut Window,
    cx: &mut Context<SheprdWindow>,
) -> Response {
    let caller = caller.into();
    let agents = match agents(&request.agents) {
        Ok(agents) => agents,
        Err(response) => return response,
    };
    let prompt = prompt_text(&request.prompt);
    if prompt.is_empty() {
        return invalid("Write a prompt");
    }
    if view
        .fan_out
        .as_ref()
        .is_some_and(|fan_out| !fan_out.composing())
    {
        return Response::error(
            ErrorCode::Busy,
            "This window's last fan-out is still open for comparison; keep a lane or close it from the workspace menu first",
        );
    }
    let opened = match kept_workspace(view, caller) {
        Some(kept) => kept.and_then(|id| open_kept_menu(view, &id, window, cx)),
        None => open_menu(view, caller, window, cx),
    };
    let workspace = match opened {
        Ok(workspace) => workspace,
        Err(response) => return response,
    };
    if view.fan_out_item().is_none() {
        view.dismiss_menu(window, cx);
        return invalid(
            "Fan-out needs a Git workspace on this machine or an SSH host, from Linux or macOS",
        );
    }
    let repo = find(view, caller)
        .map(|found| repository(&found.workspace).to_owned())
        .unwrap_or(workspace);
    view.open_fan_out(window, cx);
    let opened = view.menu.page == Some(Page::FanOut)
        && view
            .fan_out
            .as_ref()
            .is_some_and(|fan_out| fan_out.composing());
    if !opened {
        // As every other refusal here, leave no menu behind.
        view.dismiss_menu(window, cx);
        return Response::error(ErrorCode::Failed, "The fan-out dialog did not open");
    }
    let Some(fan_out) = view.fan_out.as_mut() else {
        return Response::error(ErrorCode::Failed, "The fan-out dialog did not open");
    };
    let picked: usize = agents.iter().map(|(_, count)| count).sum();
    fan_out.want(agents);
    let mut input = DialogInput::new(prompt);
    let end = input.text.len();
    input.selection = end..end;
    view.menu.input = Some(input);
    cx.notify();
    bring_forward(window, cx);
    Response::done(format!(
        "Opened fan-out for {repo} with {picked} agent(s) chosen; start it in Sheprd"
    ))
}
