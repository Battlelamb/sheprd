//! New work from a phone on a host using tmux: a chat or a shell in a
//! workspace, labelled so Sheprd puts it in a tab there, or in a new
//! workspace, in a folder or a new worktree, which Sheprd then keeps
//! (`sheprd_session::NEW_WORKSPACE_LABEL`), as for Herdr 2.

use super::{UNLISTED, scrollback};
use crate::hub::{
    CORE_LISTING, CreatedWorkspace, Error, Hub, Result, core,
    core::{Place, worktree},
    new_workspace::{Landing, NewWorkspace},
    on_core, place,
};
use serde_json::{Value, json};
use sheprd_backend::Backend;
use sheprd_chat_protocol::{ENDPOINT_ENV, EndpointId, TOKEN};
use std::{collections::BTreeMap, path::Path};

/// How the id of a phone's new workspace on tmux starts, until Sheprd
/// keeps one for it.
const NEW_WORKSPACE: &str = "tmux:new:";

/// The workspace new work in `cwd` lists in until Sheprd keeps one.
pub(super) fn new_workspace_id(cwd: &str) -> String {
    core::folder_id(NEW_WORKSPACE, cwd)
}

/// Whether `workspace` is one [`new_workspace_id`] names.
pub(in crate::hub) fn is_new_workspace(workspace: &str) -> bool {
    workspace.starts_with(NEW_WORKSPACE)
}

impl Hub {
    /// Whether new work starts in tmux: in the group of loose tmux chats or
    /// a phone's new tmux workspace, or anywhere (`workspace` or a new one)
    /// while tmux runs this host's new terminals.
    pub(in crate::hub) async fn wants_tmux(&self, workspace: Option<&str>) -> bool {
        // Tests' hubs read no settings and start nothing.
        self.search_program
            && (workspace.is_some_and(|w| w == UNLISTED || is_new_workspace(w))
                || tokio::task::spawn_blocking(super::preferred)
                    .await
                    .unwrap_or(false))
    }

    /// A shell tab in `workspace`'s folder, answered as Herdr answers one,
    /// once listed so a phone can open it.
    pub(in crate::hub) async fn new_tmux_tab(&self, workspace: &str) -> Result<Value> {
        let folder = self
            .layout()
            .workspace(workspace)
            .map_or_else(String::new, |workspace| workspace.cwd.clone());
        let workspace = workspace.to_owned();
        let pane = on_core(move || {
            let place = place(home_for(&workspace), &folder);
            open(Vec::new(), None, &folder, Some(place))
        })
        .await?;
        let mut layout = self.layout.clone();
        let listed = layout.wait_for(|layout| layout.terminal(&pane).is_some());
        // An unlisted tab is still made: the phone reloads and finds it.
        let _ = tokio::time::timeout(CORE_LISTING, listed).await;
        Ok(json!({"pane": {"pane_id": pane}}))
    }

    /// `new` in tmux, listed apart until Sheprd keeps a workspace for it.
    /// tmux has no workspaces or worktrees, so a branch's checkout is made
    /// here.
    pub(in crate::hub) async fn tmux_workspace(
        &self,
        new: NewWorkspace<'_>,
        landing: &Landing,
    ) -> Result<CreatedWorkspace> {
        let (cwd, landing) = (new.cwd.to_owned(), landing.clone());
        let (branch, root) = (new.branch.map(str::to_owned), self.worktrees.clone());
        let base = new.base.unwrap_or("HEAD").to_owned();
        let title = new.title.map(str::to_owned);
        let (pane, folder) = on_core(move || {
            let title = title.as_deref();
            let Some(branch) = branch else {
                let place = Place::New { cwd: &cwd, title };
                return Ok((open_landing(&landing, &cwd, place)?, cwd));
            };
            let root = root
                .as_deref()
                .ok_or(worktree::Error::NoHome)
                .map_err(core::Error::from)?;
            let repository = Path::new(&cwd);
            let added = worktree::add_or_checkout(repository, &branch, &base, root, || false)
                .map_err(core::Error::from)?;
            let checkout = added.checkout.to_string_lossy().into_owned();
            let place = Place::New {
                cwd: &checkout,
                title,
            };
            let started = open_landing(&landing, &checkout, place);
            // tmux refused the session, so nothing runs in the checkout,
            // and a retry must find the branch free.
            if let Err(Error::Tmux(sheprd_tmux::Error::Command(sheprd_client::Error::ScriptExit {
                ..
            }))) = &started
                && let Err(error) = worktree::remove_added(repository, &added, &branch)
            {
                tracing::warn!(%error, %branch, "A worktree without a chat stayed");
            }
            Ok((started?, checkout))
        })
        .await?;
        Ok(CreatedWorkspace {
            workspace: new_workspace_id(&folder),
            pane,
        })
    }
}

/// The workspace work in `workspace` is labelled for: the default one in
/// place of the group of loose tmux chats.
fn home_for(workspace: &str) -> &str {
    if workspace == UNLISTED {
        sheprd_session::DEFAULT_WORKSPACE
    } else {
        workspace
    }
}

/// A chat with `agent` in `cwd`, labelled for `workspace`, whose folder is
/// `folder`. Answers its pane.
pub(in crate::hub) fn open_chat(
    agent: sheprd_chat_protocol::Agent,
    launcher: &crate::hub::Launcher,
    workspace: &str,
    cwd: &str,
    folder: &str,
) -> Result<String> {
    let place = place(home_for(workspace), folder);
    open_landing(&Landing::Chat(agent, launcher.clone()), cwd, place)
}

fn open_landing(landing: &Landing, cwd: &str, place: Place<'_>) -> Result<String> {
    if let Landing::Agent(agent) = landing {
        return open(agent.start_argv(None), None, cwd, Some(place));
    }
    let endpoint = EndpointId::random().to_string();
    match landing.chat_argv(&endpoint) {
        Some(argv) => open(argv, Some(endpoint), cwd, Some(place)),
        None => open(Vec::new(), None, cwd, Some(place)),
    }
}

/// Starts `argv`, or the host's shell when it is empty, in `cwd`, placed
/// where `place` says; a `chat` listens on an endpoint of its own. Answers
/// its pane.
fn open(
    argv: Vec<String>,
    endpoint: Option<String>,
    cwd: &str,
    place: Option<Place<'_>>,
) -> Result<String> {
    let mut labels: BTreeMap<String, String> = core::place_labels(place)
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    let mut env = Vec::new();
    if let Some(endpoint) = endpoint {
        labels.insert(TOKEN.to_owned(), endpoint.clone());
        env.push((ENDPOINT_ENV.to_owned(), endpoint));
    }
    let spawn = sheprd_backend::Spawn {
        argv,
        cwd: (!cwd.is_empty()).then(|| cwd.into()),
        env,
        labels,
        ..Default::default()
    };
    let info = sheprd_tmux::Tmux::new(scrollback()).spawn(&spawn)?;
    Ok(crate::control::favorites::tmux_pane(info.id.as_str()))
}
