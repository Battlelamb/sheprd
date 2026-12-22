//! Which repository `sheprd worktree create` branches, and what from:
//! `--cwd` names a folder of another repository than the caller's, and
//! `--base` is read in that repository on its host.
use crate::{
    SheprdWindow,
    control::protocol::{ErrorCode, Response},
};
use sheprd_remote::work::{self, Base};
use std::sync::{
    atomic::AtomicBool,
    mpsc::{Receiver, sync_channel},
};

/// The base a creation starts from, as Git reads it, or why there is none.
pub(super) type Resolved = Result<String, Response>;

/// The workspace on the host at `index` whose checkout holds `cwd`: the one
/// whose folder is deepest among those `cwd` is in, else the main checkout
/// of the repository whose folder holds it. `caller` is the caller's own
/// workspace, when it is known, which wins a tie. The window need not show
/// the host or any workspace.
pub(super) fn workspace_at(
    view: &SheprdWindow,
    index: usize,
    caller: Option<&str>,
    cwd: &str,
    wait_for_git: bool,
) -> Result<String, Response> {
    let sessions = view.sessions(index);
    let scope = crate::browser::scope(&view.endpoints[index]);
    let found = sessions
        .each()
        .flat_map(|session| &session.workspaces)
        .filter_map(|workspace| {
            let root = match &workspace.worktree {
                Some(tree) => crate::worktree::checkout_root(&tree.key).filter(|_| !tree.linked),
                None if wait_for_git && discovering(view, &scope, workspace) => None,
                None => return None,
            };
            let depth = [Some(workspace.cwd.as_str()), root]
                .into_iter()
                .flatten()
                .filter(|folder| holds(folder, cwd))
                .map(str::len)
                .max()?;
            Some((depth, Some(workspace.id.as_str()) == caller, &workspace.id))
        })
        .max_by_key(|(depth, own, _)| (*depth, *own))
        .map(|(_, _, id)| id.clone())
        // An open folder that Git already ruled out must get the same
        // checkout error as one whose negative answer arrives while waiting.
        .or_else(|| {
            sessions
                .core
                .as_ref()?
                .workspaces
                .iter()
                .find(|workspace| !cwd.is_empty() && workspace.cwd == cwd)
                .map(|workspace| workspace.id.clone())
        });
    found.ok_or_else(|| {
        Response::error(
            ErrorCode::WorkspaceNotFound,
            format!(
                "No workspace on this host is open in {cwd}; open one there first with \
                 `sheprd space create --cwd {cwd}`, then run this again"
            ),
        )
    })
}

/// Space creation can finish before the host's first checkout batch.
pub(super) fn discovering(
    view: &SheprdWindow,
    scope: &crate::browser::Scope,
    workspace: &sheprd_session::Workspace,
) -> bool {
    workspace.keeper == sheprd_session::Keeper::App
        && workspace.worktree.is_none()
        && !workspace.cwd.is_empty()
        && !view.checkout_answered(scope, &workspace.cwd)
}

/// Whether `path` is `folder` or inside it. These are host paths, so either
/// separator counts and nothing is read from this computer's disk.
fn holds(folder: &str, path: &str) -> bool {
    let folder = folder.trim_end_matches(['/', '\\']);
    if folder.is_empty() {
        return false;
    }
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

/// Reads `base` in workspace `id`'s repository on the host at `index`, in
/// the background; the answer is its revision or a refusal naming the
/// repository, with the local branch it probably meant. With
/// `own_checkout`, the commit checked out in the workspace's own folder
/// instead, which a linked worktree's main checkout does not share.
pub(super) fn resolve(
    view: &SheprdWindow,
    index: usize,
    id: &str,
    base: &str,
    own_checkout: bool,
) -> Result<Receiver<Resolved>, Response> {
    let sessions = view.sessions(index);
    let workspace = sessions
        .workspace(id)
        .ok_or_else(|| super::not_found(format!("No window shows workspace {id}")))?;
    let tree = workspace.worktree.as_ref();
    // The repository's main checkout, which a Herdr 1 shell may have left,
    // else the workspace's own folder; `own_checkout` reads the commit
    // checked out in the workspace's folder instead of `base`.
    let checkout = tree
        .filter(|_| !own_checkout)
        .and_then(|tree| crate::worktree::checkout_root(&tree.key))
        .unwrap_or(&workspace.cwd)
        .to_owned();
    let repository = super::super::repository(workspace).to_owned();
    let endpoint = &view.endpoints[index];
    let host = work::host_for_kept(&endpoint.connection.target)
        .map_err(|error| Response::error(ErrorCode::Failed, error.to_string()))?;
    let base = base.to_owned();
    let (send, rx) = sync_channel(1);
    std::thread::Builder::new()
        .name("worktree-base".into())
        .spawn(move || {
            let cancelled = AtomicBool::new(false);
            let resolved = if own_checkout {
                work::head_commit(&host, &checkout, &cancelled)
            } else {
                work::resolve_base(&host, &checkout, &base, &cancelled)
            };
            let _ = send.send(answer(resolved, &base, &repository, &checkout));
        })
        .map_err(|error| {
            tracing::warn!(%error, "Could not start reading the worktree base");
            Response::error(ErrorCode::Failed, "Could not read --base in the repository")
        })?;
    Ok(rx)
}

/// What the caller hears of `resolved`, the base `base` read in
/// `repository` at `checkout`.
fn answer(resolved: work::Result<Base>, base: &str, repository: &str, checkout: &str) -> Resolved {
    match resolved {
        Ok(Base::Found(revision)) => Ok(revision),
        Ok(Base::Missing { local }) => {
            let meant = local
                .map(|local| format!(" Did you mean `{local}`?"))
                .unwrap_or_default();
            Err(Response::error(
                ErrorCode::InvalidRequest,
                format!(
                    "No branch, tag, or commit named `{base}` in {repository} ({checkout}).{meant} \
                     To branch another repository, pass --cwd with a folder of it."
                ),
            ))
        }
        Err(error) => Err(Response::error(
            ErrorCode::Failed,
            format!("Could not read --base `{base}` in {repository}: {error}"),
        )),
    }
}

#[cfg(test)]
mod tests;
