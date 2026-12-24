//! A phone's new workspace: in a folder, on a worktree when a branch is
//! given (a new branch, or a local one as it is), or in a checkout of the
//! repository that exists already, with a chat or a shell in it.
//!
//! Without an explicit backend, a worktree of a repository Herdr 1 shows
//! is made by Herdr 1 from that repository’s workspace, so it
//! joins the repository's group in every client. Its chat starts in the
//! shell Herdr 1 opens there, as the desktop's does, so the workspace holds
//! the chat alone and no idle shell beside it. Any other new workspace goes
//! to tmux on a host using it, else to the core, which Sheprd keeps a
//! workspace for either way, or to Herdr 1 when no core answers.

use super::{
    ApiMethod, CreatedWorkspace, Error, Hub, Launcher, Layout, Result, command_line, core,
    created_tab, direct_command_line, on_core, sessions, tab_params,
};
use crate::native::changes::local::git;
use serde_json::{Value, json};
use sheprd_backend::WorktreeBackend as Backend;
use sheprd_chat_protocol::Agent;
use sheprd_client::herdr::AgentKind;
use std::path::{Path, PathBuf};

/// What a phone's new workspace asks for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NewWorkspace<'a> {
    pub(crate) agent: Agent,
    /// Where a new `branch` starts, a full ref such as a fetched pull
    /// request's head; `None` for the checkout's own branch.
    pub(crate) base: Option<&'a str>,
    /// A worktree on this branch, else the folder itself. A branch that
    /// exists locally is checked out as it is.
    pub(crate) branch: Option<&'a str>,
    /// A checkout of `cwd`'s repository that exists already, opened in a
    /// workspace of its own instead; the caller checked it is one.
    pub(crate) checkout: Option<&'a str>,
    pub(crate) cwd: &'a str,
    /// A workspace of its own even when one is already in `cwd`, as a chat
    /// outside any project wants in the home folder. Herdr 1 always makes
    /// one; the core's shared document otherwise joins the folder's.
    pub(crate) separate: bool,
    /// The Herdr 1 session this daemon follows by that name; the primary
    /// otherwise.
    pub(crate) session: Option<&'a str>,
    /// A shell, not a chat with `agent`, in the new workspace.
    pub(crate) shell: bool,
    /// The name the person gave the workspace; else it is named for its
    /// folder or branch.
    pub(crate) title: Option<&'a str>,
}

impl NewWorkspace<'_> {
    /// Outside Herdr 1 an existing checkout is a folder like any other.
    fn in_checkout(self) -> Self {
        match self.checkout {
            Some(cwd) => Self {
                cwd,
                base: None,
                branch: None,
                checkout: None,
                ..self
            },
            None => self,
        }
    }
}

/// The program to run in the workspace’s first pane.
#[derive(Clone, Debug)]
pub(super) enum Landing {
    Chat(Agent, Launcher),
    Shell,
    Agent(AgentKind),
    T3 { program: PathBuf, token: PathBuf },
}

impl Landing {
    /// T3 reads its endpoint from the command line, unlike a regular chat.
    pub(super) fn chat_argv(&self, endpoint: &str) -> Option<Vec<String>> {
        match self {
            Self::Shell | Self::Agent(_) => None,
            Self::Chat(agent, launcher) => Some(launcher.argv(*agent)),
            Self::T3 { program, token } => Some(vec![
                program.to_string_lossy().into_owned(),
                "t3".into(),
                "--new".into(),
                "--token-file".into(),
                token.to_string_lossy().into_owned(),
                "--endpoint".into(),
                endpoint.to_owned(),
            ]),
        }
    }
}

fn t3_token() -> Option<PathBuf> {
    sheprd_client::local_path::home_dir()
        .map(|home| home.join(".sheprd-t3-token"))
        .filter(|token| token.is_file())
}

impl Hub {
    /// Check availability without starting a daemon just to show the menu.
    /// Offline hubs never probe the machine running the tests.
    pub(crate) async fn workspace_options(&self) -> Result<(Vec<Backend>, Vec<AgentKind>)> {
        let herdr = self.primary.borrow().connected || self.sessions.first_connected().is_some();
        let active = self.active_core().is_some();
        let search = self.search_program;
        let program = self.program().is_some();
        on_core(move || {
            let login = search.then(sheprd_client::login_env::path).flatten();
            let installed = |name| search && super::wake::find(name, login.as_deref()).is_some();
            let core = active || installed(sheprd_core_client::PROGRAM);
            let tmux = cfg!(feature = "tmux") && installed("tmux");
            let sheprd = program || (search && super::sheprd::socket_present());
            let mut offered = Vec::new();
            if core {
                offered.push(Backend::CORE);
            }
            if herdr {
                offered.push(Backend::HERDR);
            }
            if sheprd {
                offered.push(Backend::SHEPRD);
            }
            if tmux {
                offered.push(Backend::TMUX);
            }
            if search && program && t3_token().is_some() {
                let uses_tmux = super::wake::settings_path().is_some_and(|path| {
                    super::wake::chosen(&path) == sheprd_backend::TerminalBackend::Tmux
                });
                let ready = if uses_tmux { tmux } else { core };
                if ready {
                    offered.push(Backend::T3);
                }
            }
            let terminals = AgentKind::ALL
                .into_iter()
                .filter(|agent| installed(agent.binary()))
                .collect();
            Ok((offered, terminals))
        })
        .await
    }

    /// Creation has already succeeded. A prompt that could not be confirmed
    /// is reported separately so retrying never creates another worktree.
    pub(crate) async fn prompt_new_agent(&self, pane: String, prompt: String) -> bool {
        let Some(core) = self.active_core() else {
            return false;
        };
        on_core(move || core.prompt_new_agent(&pane, &prompt))
            .await
            .is_ok()
    }

    /// Only an already connected core can guarantee a new workspace with
    /// the continuation as its first and only process.
    pub(crate) fn fork_root(&self) -> Option<PathBuf> {
        self.active_core()?;
        self.worktrees.clone()
    }

    pub(crate) async fn open_fork(
        &self,
        cwd: &str,
        agent: Agent,
        start: super::Continuation,
    ) -> Result<String> {
        let core = self.active_core().ok_or(Error::NotConnected)?;
        let mut launcher = self.launcher().await?;
        launcher.continuation = Some(start);
        let new = NewWorkspace {
            agent,
            base: None,
            branch: None,
            checkout: None,
            cwd,
            separate: true,
            session: None,
            shell: false,
            title: None,
        };
        self.core_workspace(core, new, &Landing::Chat(agent, launcher))
            .await
            .map(|created| created.pane)
    }

    /// Creates `new`, answering its workspace and its chat's pane. While a
    /// core answers the chat starts there.
    pub(crate) async fn create_workspace(&self, new: NewWorkspace<'_>) -> Result<CreatedWorkspace> {
        self.create_finder(new, None, None, None).await
    }

    /// [`Self::create_workspace`], whose chat looks for what a search did
    /// not find with what is in the file `find`.
    pub(crate) async fn create_finder(
        &self,
        new: NewWorkspace<'_>,
        find: Option<&Path>,
        backend: Option<Backend>,
        terminal: Option<AgentKind>,
    ) -> Result<CreatedWorkspace> {
        // As in [`Hub::start_chat`]: the program here cannot run in a
        // distribution, and a core would open the chat on this computer.
        if new.session.is_some_and(sessions::is_wsl) {
            return Err(Error::WslChat);
        }
        // A shell needs no chat program, so a computer without one can
        // still open a terminal.
        let landing = if backend == Some(Backend::T3) {
            let token =
                on_core(|| t3_token().ok_or(Error::BackendUnavailable(Backend::T3))).await?;
            Landing::T3 {
                program: self.program().ok_or(Error::ProgramMissing)?,
                token,
            }
        } else if let Some(agent) = terminal {
            Landing::Agent(agent)
        } else if new.shell {
            Landing::Shell
        } else {
            Landing::Chat(new.agent, self.finder(find).await?)
        };
        // An explicit choice takes precedence over the repository owner and
        // host preference. Never start a different daemon on a failed choice.
        if let Some(chosen) = backend.filter(|choice| *choice != Backend::HERDR) {
            let new = new.in_checkout();
            if chosen == Backend::SHEPRD || (chosen == Backend::T3 && self.wants_sheprd().await) {
                return self.sheprd_workspace(new, &landing).await;
            }
            #[cfg(feature = "tmux")]
            if chosen == Backend::TMUX || (chosen == Backend::T3 && self.wants_tmux(None).await) {
                return self.tmux_workspace(new, &landing).await;
            }
            #[cfg(not(feature = "tmux"))]
            if chosen == Backend::TMUX {
                return Err(Error::BackendUnavailable(chosen));
            }
            return self
                .core_workspace(self.selected_core().await?, new, &landing)
                .await;
        }
        let named_session = new
            .session
            .is_some_and(|name| self.sessions.get(name).is_some());
        let wants_sheprd = backend.is_none() && !named_session && self.wants_sheprd().await;
        let core = if backend.is_none() && !wants_sheprd {
            self.core_for_work().await?
        } else {
            None
        };
        if new.checkout.is_some() || new.branch.is_some() {
            let session = new.session.filter(|name| self.sessions.get(name).is_some());
            let cwd = PathBuf::from(new.cwd);
            // Git, not a workspace's folder, says which repository `cwd`
            // is: a workspace's folder follows its shell elsewhere.
            let layout = self.layout();
            let owner = self.core.clone();
            // The primary's own rows: a merged row Herdr 1 does not list,
            // as one of tmux's or the core's, is not Herdr 1's to grow.
            let primary = self.primary.borrow().clone();
            let session = session.map(str::to_owned);
            let repository = on_core(move || {
                Ok(Checkout::of(&cwd).and_then(|checkout| {
                    herdr_1_repository(&layout, &checkout, session.as_deref(), |id| {
                        owner.as_ref().is_some_and(|core| core.keeps_workspace(id))
                            || (sessions::split_id(id).0.is_none()
                                && primary.workspace(id).is_none())
                    })
                }))
            })
            .await?;
            match (repository, new.checkout, new.branch) {
                (Some(source), Some(path), _) => {
                    return self
                        .herdr_1_checkout(&source.workspace, path, new, &landing, backend.is_some())
                        .await;
                }
                (Some(source), None, Some(branch)) => {
                    let worktree = Worktree {
                        base: new.base.or(source.base.as_deref()),
                        branch,
                        repository: &source.workspace,
                        title: new.title,
                    };
                    return self.herdr_1_worktree(worktree, &landing).await;
                }
                _ => {}
            }
        }
        let new = new.in_checkout();
        if backend == Some(Backend::HERDR) {
            return self.herdr_1_workspace(new, &landing).await;
        }
        // Sheprd daemon keeps no Herdr 1 session: work asked for in a named
        // one stays there.
        if wants_sheprd {
            return self.sheprd_workspace(new, &landing).await;
        }
        // tmux keeps no Herdr 1 session: work asked for in a named one stays
        // there.
        #[cfg(feature = "tmux")]
        if !named_session && self.wants_tmux(None).await {
            return self.tmux_workspace(new, &landing).await;
        }
        if let Some(core) = core {
            return self.core_workspace(core, new, &landing).await;
        }
        self.herdr_1_workspace(new, &landing).await
    }

    async fn wants_sheprd(&self) -> bool {
        // Tests' hubs read no settings and start nothing.
        self.search_program
            && tokio::task::spawn_blocking(super::sheprd::preferred)
                .await
                .unwrap_or(false)
    }

    async fn sheprd_workspace(
        &self,
        new: NewWorkspace<'_>,
        landing: &Landing,
    ) -> Result<CreatedWorkspace> {
        let cwd = new.cwd.to_owned();
        let title = new.title.map(str::to_owned);
        let branch = new.branch.map(str::to_owned);
        let base = new.base.map(str::to_owned);
        let root = self.worktrees.clone();
        let agent = new.agent;
        let shell = new.shell;
        let separate = new.separate;
        let landing = landing.clone();
        tokio::task::spawn_blocking(move || {
            let req = NewWorkspace {
                agent,
                base: base.as_deref(),
                branch: branch.as_deref(),
                checkout: None,
                cwd: &cwd,
                separate,
                session: None,
                shell,
                title: title.as_deref(),
            };
            super::sheprd::create_workspace_sync(&req, &landing, root.as_deref())
        })
        .await
        .map_err(|_| Error::NotConnected)?
    }

    /// `new` on the core, in its unlisted group until Sheprd keeps a
    /// workspace for it: the core has no workspaces or worktrees, so a
    /// branch's checkout is made here.
    async fn core_workspace(
        &self,
        core: std::sync::Arc<core::Source>,
        new: NewWorkspace<'_>,
        landing: &Landing,
    ) -> Result<CreatedWorkspace> {
        // Herdr 2 keeps no Herdr 1 session: asked for a named one, the
        // workspace could not be where it was asked for.
        if new
            .session
            .is_some_and(|name| self.sessions.get(name).is_some())
        {
            return Err(Error::SessionOnHerdr2);
        }
        let (cwd, landing) = (new.cwd.to_owned(), landing.clone());
        let (branch, root) = (new.branch.map(str::to_owned), self.worktrees.clone());
        let base = new.base.unwrap_or("HEAD").to_owned();
        let title = new.title.map(str::to_owned);
        let separate = new.separate;
        let (pane, folder, kept) = on_core(move || {
            let title = title.as_deref();
            let (pane, folder) = match branch {
                Some(branch) => core.open_worktree(
                    &landing,
                    core::NewCheckout {
                        repository: &cwd,
                        branch: &branch,
                        base: &base,
                        root: root.as_deref(),
                    },
                    title,
                ),
                // Sheprd keeps a workspace for it, in this folder.
                None => core
                    .open_landing(&landing, &cwd, Some(core::Place::New { cwd: &cwd, title }))
                    .map(|pane| (pane, cwd)),
            }?;
            let named = match &landing {
                Landing::Chat(agent, _) => agent.display_name(),
                Landing::Shell => SHELL_TITLE,
                Landing::Agent(agent) => agent.name(),
                Landing::T3 { .. } => Backend::T3.label(),
            };
            // Kept in the core's shared document at once, titled as the
            // phone shows it; its label still asks a desktop to keep it.
            let kept = core
                .share_new_workspace(&folder, &pane, title, named, separate)
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "A phone's new workspace waits for Sheprd to keep it");
                    None
                });
            Ok((pane, folder, kept))
        })
        .await?;
        // Otherwise listed apart until Sheprd keeps its workspace.
        Ok(CreatedWorkspace {
            workspace: kept.unwrap_or_else(|| core::new_workspace_id(&folder)),
            pane,
        })
    }

    /// A worktree Herdr 1 makes from `worktree.repository`'s workspace, in a
    /// workspace of its own there, with the chat typed into its first pane.
    ///
    /// Not on a core even while one answers: Herdr 1 always opens that
    /// shell, and a workspace's last tab cannot close without the workspace,
    /// so a chat in another tab would leave the shell idle beside it.
    async fn herdr_1_worktree(
        &self,
        worktree: Worktree<'_>,
        landing: &Landing,
    ) -> Result<CreatedWorkspace> {
        let created = self
            .call(ApiMethod::WorktreeCreate, worktree.params())
            .await?;
        self.land_in_root(&created, landing).await
    }

    /// A checkout of the repository of `repository`'s workspace that exists
    /// already, opened by Herdr 1 so it joins the repository's group. One
    /// some workspace has open already gets a new tab there instead.
    async fn herdr_1_checkout(
        &self,
        repository: &str,
        path: &str,
        new: NewWorkspace<'_>,
        landing: &Landing,
        explicit: bool,
    ) -> Result<CreatedWorkspace> {
        let mut params = json!({"workspace_id": repository, "path": path, "focus": false});
        if let Some(title) = new.title {
            params["label"] = title.into();
        }
        let opened = self.call(ApiMethod::WorktreeOpen, params).await?;
        if opened["already_open"].as_bool() != Some(true) {
            return self.land_in_root(&opened, landing).await;
        }
        let workspace = answered(&opened["workspace"]["workspace_id"])?;
        let pane = match landing {
            Landing::Chat(agent, _) if !explicit => {
                self.start_chat(&workspace, *agent, None).await?
            }
            Landing::Shell if !explicit => self.new_terminal(&workspace).await?,
            _ => {
                // start_chat and new_terminal consult the host preference.
                // An explicit Herdr 1 tab must stay in this session.
                let tab = self
                    .call(
                        ApiMethod::TabCreate,
                        json!({
                            "workspace_id": workspace, "cwd": path, "focus": false,
                        }),
                    )
                    .await?;
                let (_, pane) = created_tab(&tab).ok_or(Error::Response)?;
                self.start_in_shell(&pane, landing).await?;
                pane
            }
        };
        Ok(CreatedWorkspace { workspace, pane })
    }

    async fn start_in_shell(&self, pane: &str, landing: &Landing) -> Result<()> {
        match landing {
            Landing::Chat(agent, launcher) => {
                self.run_line(pane, &direct_command_line(launcher, *agent))
                    .await
            }
            Landing::Agent(agent) => self.run_line(pane, agent.binary()).await,
            Landing::Shell => Ok(()),
            Landing::T3 { .. } => Err(Error::BackendUnavailable(Backend::T3)),
        }
    }

    /// The workspace Herdr 1 `answer`ed with its first pane, a shell in its
    /// folder, where a chat starts unless the shell is what was asked for.
    async fn land_in_root(&self, answer: &Value, landing: &Landing) -> Result<CreatedWorkspace> {
        let workspace = answered(&answer["workspace"]["workspace_id"])?;
        let pane = answered(&answer["root_pane"]["pane_id"])?;
        self.start_in_shell(&pane, landing).await.inspect_err(|error| {
            tracing::warn!(%error, %workspace, "A new worktree's agent did not start; the worktree stays");
        })?;
        Ok(CreatedWorkspace { workspace, pane })
    }

    /// `new` in Herdr 1, which no core stands in for: a workspace in its
    /// folder, and a worktree from it when a branch is given.
    async fn herdr_1_workspace(
        &self,
        new: NewWorkspace<'_>,
        landing: &Landing,
    ) -> Result<CreatedWorkspace> {
        let mut params = json!({"cwd": new.cwd, "focus": false});
        if let (Some(title), None) = (new.title, new.branch) {
            params["label"] = title.into();
        }
        let opened = self
            .call_in(new.session, ApiMethod::WorkspaceCreate, params)
            .await?;
        let workspace = answered(&opened["workspace"]["workspace_id"])?;
        let Some(branch) = new.branch else {
            let Landing::Chat(agent, launcher) = landing else {
                return self.land_in_root(&opened, landing).await;
            };
            let response = self
                .call(
                    ApiMethod::TabCreate,
                    tab_params(&workspace, new.cwd, *agent, &launcher.program),
                )
                .await?;
            let (_, pane) = created_tab(&response).ok_or(Error::Response)?;
            self.run_line(&pane, &command_line(launcher, *agent))
                .await?;
            return Ok(CreatedWorkspace { workspace, pane });
        };
        let worktree = Worktree {
            base: new.base,
            branch,
            repository: &workspace,
            title: new.title,
        };
        self.herdr_1_worktree(worktree, landing).await
    }
}

/// What a new workspace with a shell is called until Sheprd names it.
pub(super) const SHELL_TITLE: &str = "Terminal";

/// A new worktree Herdr 1 makes.
#[derive(Clone, Copy, Debug)]
struct Worktree<'a> {
    /// The full ref it starts from; `None` for the repository's `HEAD`.
    base: Option<&'a str>,
    branch: &'a str,
    /// The workspace of the repository it is made from.
    repository: &'a str,
    title: Option<&'a str>,
}

impl Worktree<'_> {
    /// Its `worktree.create` parameters; a title names the new workspace.
    fn params(self) -> Value {
        let mut params = json!({
            "workspace_id": self.repository,
            "branch": self.branch,
            "focus": false,
        });
        if let Some(title) = self.title {
            params["label"] = title.into();
        }
        if let Some(base) = self.base {
            params["base"] = base.into();
        }
        params
    }
}

/// A non-empty id or path Herdr answered.
fn answered(value: &Value) -> Result<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .ok_or(Error::Response)
}

/// Where Herdr 1 makes a new worktree from: the workspace of the
/// repository's own checkout, and the ref it starts from when that is not
/// the checkout's `HEAD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) workspace: String,
    pub(super) base: Option<String>,
}

/// The checkout a folder is in, as Git and Herdr 1 name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Checkout {
    /// Its repository's Git directory, which Herdr 1 keys workspaces by.
    pub(super) common_dir: PathBuf,
    /// A linked worktree, not the repository's own checkout.
    pub(super) linked: bool,
    /// Its branch's full ref; `None` when detached.
    pub(super) branch: Option<String>,
}

impl Checkout {
    /// The checkout `cwd` is in, `None` outside one. Runs Git: call it
    /// off the async workers.
    fn of(cwd: &Path) -> Option<Self> {
        let dirs = git(
            cwd,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-common-dir",
                "--git-dir",
            ],
        )
        .ok()?;
        let branch = git(cwd, &["symbolic-ref", "--quiet", "HEAD"]).ok();
        Self::parse(&dirs, branch.as_deref(), canonical_path)
    }

    /// From `rev-parse`'s common and Git directories and `symbolic-ref`'s
    /// branch, with paths made canonical as Herdr 1's keys are.
    fn parse(
        dirs: &str,
        branch: Option<&str>,
        canonical: impl Fn(&Path) -> PathBuf,
    ) -> Option<Self> {
        let mut lines = dirs.lines().map(str::trim).filter(|line| !line.is_empty());
        let common_dir = canonical(Path::new(lines.next()?));
        let git_dir = canonical(Path::new(lines.next()?));
        let branch = branch
            .map(str::trim)
            .filter(|branch| branch.starts_with("refs/heads/"))
            .map(str::to_owned);
        Some(Self {
            linked: git_dir != common_dir,
            common_dir,
            branch,
        })
    }
}

fn canonical_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// Where Herdr 1 makes a new worktree in `checkout` from, among
/// `session`'s workspaces (the primary's when `None`): the workspace of
/// its repository's own checkout, keyed by its Git directory, and for a
/// linked worktree its branch, as the desktop's new worktree does: Herdr 1
/// refuses a linked checkout as the source.
///
/// `None` when Herdr 1 shows no such checkout, and tmux or the core makes
/// it as before. Workspaces Sheprd keeps for Herdr 2 or tmux (`kept`),
/// tmux's and a core's new workspaces, and WSL's are not Herdr 1's to grow
/// here.
pub(super) fn herdr_1_repository(
    layout: &Layout,
    checkout: &Checkout,
    session: Option<&str>,
    kept: impl Fn(&str) -> bool,
) -> Option<Source> {
    let base = match (checkout.linked, &checkout.branch) {
        (false, _) => None,
        (true, Some(branch)) => Some(branch.clone()),
        (true, None) => return None,
    };
    let mut eligible = layout.workspaces.iter().filter(|workspace| {
        sessions::split_id(&workspace.id).0 == session
            && !sessions::in_wsl(&workspace.id)
            && !core::is_new_workspace(&workspace.id)
            && workspace.id != core::UNLISTED
            // tmux's own rows: its group and a phone's new workspaces.
            && !workspace.id.starts_with("tmux:")
            && !kept(&workspace.id)
    });
    let workspace = eligible
        .clone()
        .find(|workspace| {
            workspace.worktree.as_ref().is_some_and(|tree| {
                !tree.is_linked_worktree && Path::new(&tree.key) == checkout.common_dir
            })
        })
        .or_else(|| {
            // Before the first worktree, Herdr can omit repository metadata.
            // worktree.create discovers Git and groups the original workspace too.
            eligible.find(|workspace| {
                workspace.worktree.is_none()
                    && !workspace.cwd.is_empty()
                    && canonical_path(&Path::new(&workspace.cwd).join(".git"))
                        == checkout.common_dir
            })
        })?;
    Some(Source {
        workspace: workspace.id.clone(),
        base,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
