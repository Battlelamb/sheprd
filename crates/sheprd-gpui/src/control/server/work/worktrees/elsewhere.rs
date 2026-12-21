//! `sheprd worktree create --yes --host HOST`: the caller's repository
//! branched on another host than the caller's. The same repository there is
//! found as the dialog's host picker finds it (by remote URL, else by name,
//! cloned when missing), and the new workspace is kept there in the
//! background, whatever host the window shows.
use super::{CreateNowStep, Pending, needs_checkout, not_found};
use crate::{
    SheprdWindow,
    control::protocol::{ErrorCode, Response},
    dispatch::{Dispatched, History, Job, Then},
    menu::KeptAnswer,
};
use gpui::Context;
use sheprd_backend::WorktreeBackend;

/// The other host a creation goes to, pinned when it is asked for.
#[derive(Debug)]
pub(super) struct Destination {
    endpoint_id: String,
    target: Box<sheprd_client::ConnectTarget>,
}

impl Destination {
    /// The host at `index`, which keeps the new workspace for herdr-core:
    /// the only backend a dispatch lands a command-line creation on.
    pub(super) fn of(
        view: &SheprdWindow,
        index: usize,
        backend: Option<WorktreeBackend>,
    ) -> Result<Self, Response> {
        if backend.is_some_and(|backend| backend != WorktreeBackend::CORE) {
            return Err(Response::error(
                ErrorCode::Unsupported,
                "A worktree on another host uses herdr-core; drop --backend or pass --backend herdr-core",
            ));
        }
        let endpoint = &view.endpoints[index];
        Ok(Self {
            endpoint_id: endpoint.id.clone(),
            target: Box::new(endpoint.connection.target.clone()),
        })
    }

    /// Where the host is in the window now, unless it was removed or
    /// pointed elsewhere.
    pub(super) fn index(&self, view: &SheprdWindow) -> Result<usize, Response> {
        view.endpoints
            .iter()
            .position(|endpoint| {
                endpoint.id == self.endpoint_id && endpoint.connection.target == *self.target
            })
            .ok_or_else(|| not_found("The destination host changed"))
    }
}

/// A dispatch job making the worktree on the other host.
pub(super) struct Dispatching {
    job: Job,
    destination: Destination,
    repo: String,
    branch: String,
}

impl std::fmt::Debug for Dispatching {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dispatching")
            .field("destination", &self.destination)
            .field("repo", &self.repo)
            .field("branch", &self.branch)
            .finish_non_exhaustive()
    }
}

impl Dispatching {
    /// What the job made, once it is done.
    pub(super) fn poll(&mut self) -> Option<Result<Dispatched, String>> {
        self.job.poll().1
    }
}

/// Starts making `pending`'s worktree on `destination`, from the caller's
/// repository on the host at `index`: an agent asked for starts there once
/// the workspace is kept, as a chat's home launch does.
pub(super) fn start(
    view: &mut SheprdWindow,
    index: usize,
    pending: Pending,
    destination: Destination,
) -> Result<CreateNowStep, Response> {
    let label = view.endpoints[destination.index(view)?].label.clone();
    let workspace = view
        .sessions(index)
        .workspace(&pending.id)
        .cloned()
        .ok_or_else(|| not_found("The workspace closed"))?;
    let tree = workspace.worktree.as_ref().ok_or_else(needs_checkout)?;
    let unavailable = || {
        Response::error(
            ErrorCode::Unsupported,
            format!(
                "Sheprd cannot make a worktree of {} on {label} from here",
                tree.label
            ),
        )
    };
    let origin = view
        .dispatch_origin_at(index, pending.keeper, &pending.id, &tree.key, &tree.label)
        .ok_or_else(unavailable)?;
    let to = view
        .destination_of(&destination.endpoint_id, true)
        .ok_or_else(unavailable)?;
    let branch = pending
        .branch
        .unwrap_or_else(crate::worktree::proposed_branch);
    let then = Then::KeptWorktree {
        base: pending.base.unwrap_or_else(|| "HEAD".to_owned()),
        branch: branch.clone(),
        label: None,
    };
    let job = Job::on_host(origin, to, then);
    if let Some((agent, prompt)) = pending.chat {
        let answer = view
            .create_chat_worktree_elsewhere(
                job,
                destination.endpoint_id,
                *destination.target,
                agent,
                prompt,
                pending.creator,
            )
            .map_err(|message| Response::error(ErrorCode::Failed, message))?;
        return Ok(CreateNowStep::Creating(answer));
    }
    Ok(CreateNowStep::Elsewhere(Box::new(Dispatching {
        job,
        destination,
        repo: tree.label.clone(),
        branch,
    })))
}

/// Keeps the workspace for what the job made, in the background on its
/// host, with a shell and the repository's setup script, and answers as a
/// creation on the caller's host does.
pub(super) fn land(
    view: &mut SheprdWindow,
    dispatching: Dispatching,
    arrival: Dispatched,
    cx: &mut Context<SheprdWindow>,
) -> Result<CreateNowStep, Response> {
    let Dispatched::Kept {
        endpoint_id,
        path,
        label,
        checkout,
        ..
    } = arrival
    else {
        return Err(Response::error(
            ErrorCode::Failed,
            "The other host made a Herdr 1 workspace instead",
        ));
    };
    let Dispatching {
        destination,
        repo,
        branch,
        ..
    } = dispatching;
    if endpoint_id != destination.endpoint_id {
        return Err(not_found("The destination host changed"));
    }
    let scope = view
        .worktree_host_scope(&endpoint_id, &destination.target)
        .ok_or_else(|| not_found("The destination host changed"))?;
    if let Some(checkout) = &checkout {
        view.remember_checkout(
            &scope,
            path.clone(),
            sheprd_vcs::git::Identity {
                branch: Some(branch.clone()),
                key: checkout.repo_key.clone(),
                label: repo.clone(),
                linked: true,
                root: path.clone(),
            },
        );
    }
    History::update(cx, |history| history.record(&repo, &endpoint_id));
    let answer = KeptAnswer::default();
    view.land_cli_dispatched(
        &scope,
        &endpoint_id,
        label.as_deref(),
        &path,
        branch,
        &answer,
        cx,
    );
    if let Some(checkout) = checkout
        && let Some(setup) = view.dispatched_setup(endpoint_id, repo, checkout, false)
    {
        view.queue_kept_setup(setup);
    }
    Ok(CreateNowStep::Creating(answer))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
impl Dispatching {
    /// A dispatch to the host at `index` already done with `result`.
    pub(super) fn finished_for_test(
        view: &SheprdWindow,
        index: usize,
        result: crate::Result<Dispatched>,
    ) -> Self {
        Self {
            job: Job::finished(&view.endpoints[index].label, "tools", result),
            destination: Destination::of(view, index, None).unwrap_or_else(|_| unreachable!()),
            repo: "tools".into(),
            branch: "lane".into(),
        }
    }
}
