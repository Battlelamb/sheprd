//! Checkout sharing is local to one host, across both keepers. The repository
//! key identifies its main checkout. Linked worktrees also need the folder
//! because every checkout in a repository shares the same Git directory.

use sheprd_client::protocol::AgentStatus;
use sheprd_session::{Session, Workspace};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// What a row says about the checkout it shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sharing {
    /// A workspace sharing files without simultaneous agent activity.
    Quiet,
    /// Agents work in this workspace and in another one on the same
    /// checkout at once, so their changes can overwrite each other's.
    Contended,
}

impl Sharing {
    /// How scripts and the host layout read it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Quiet => "checkout",
            Self::Contended => "contended",
        }
    }
}

/// Compare paths on the endpoint without accessing the client's filesystem.
fn folder(path: &str) -> Option<Cow<'_, str>> {
    if path.starts_with('/') {
        let path = path.trim_end_matches('/');
        return (!path.is_empty()).then_some(Cow::Borrowed(path));
    }
    if path.starts_with(r"\\") || path.as_bytes().get(1) == Some(&b':') {
        let path = path.trim_end_matches(['/', '\\']).replace('\\', "/");
        return Some(Cow::Owned(path.to_lowercase()));
    }
    None
}

/// A local snapshot for one deletion check. Resolve aliases on the
/// background worker only. Remote paths must never hit this filesystem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalFolders {
    root: Option<std::path::PathBuf>,
    folders: HashMap<String, Option<std::path::PathBuf>>,
}

impl LocalFolders {
    pub(crate) fn capture(sessions: &crate::session_model::Sessions) -> HashSet<String> {
        sessions
            .workspaces()
            .map(|space| space.cwd.clone())
            .collect()
    }

    pub(crate) fn resolve(path: &str, folders: HashSet<String>) -> Self {
        let canonical = |name: &str| {
            let path = std::path::Path::new(name);
            path.is_absolute()
                .then(|| path.canonicalize().ok())
                .flatten()
        };
        Self {
            root: canonical(path),
            folders: folders
                .into_iter()
                .map(|name| {
                    let resolved = canonical(&name);
                    (name, resolved)
                })
                .collect(),
        }
    }

    /// New folders need another check before confirming or auto-removing.
    pub(crate) fn covers(&self, sessions: &crate::session_model::Sessions) -> bool {
        sessions
            .workspaces()
            .all(|space| self.folders.contains_key(&space.cwd))
    }

    pub(crate) fn root_known(&self) -> bool {
        self.root.is_some()
    }

    fn contains(&self, cwd: &str) -> bool {
        self.root
            .as_ref()
            .zip(self.folders.get(cwd).and_then(Option::as_ref))
            .is_some_and(|(root, folder)| folder.starts_with(root))
    }
}

/// The removal path is authoritative even while Git metadata loads or
/// another shell is in a subdirectory. Never match a sibling by prefix.
pub(crate) fn other_spaces<'a>(
    sessions: &'a crate::session_model::Sessions,
    keeper: sheprd_session::Keeper,
    id: &'a str,
    path: &'a str,
    local: Option<&'a LocalFolders>,
) -> impl Iterator<Item = &'a Workspace> {
    let root = folder(path);
    sessions.workspaces().filter(move |space| {
        if space.keeper == keeper && space.id == id {
            return false;
        }
        if local.is_some_and(|folders| folders.contains(&space.cwd)) {
            return true;
        }
        let (Some(root), Some(cwd)) = (root.as_deref(), folder(&space.cwd)) else {
            return false;
        };
        cwd == root
            || cwd
                .strip_prefix(root)
                .is_some_and(|tail| tail.starts_with('/'))
    })
}

#[derive(Hash, PartialEq, Eq)]
enum Checkout<'a> {
    Main(&'a str),
    Linked(&'a str, Cow<'a, str>),
}

fn checkout(workspace: &Workspace) -> Option<Checkout<'_>> {
    let tree = workspace.worktree.as_ref()?;
    if tree.linked {
        return Some(Checkout::Linked(&tree.key, folder(&workspace.cwd)?));
    }
    (!sheprd_github::checkout::left_checkout(&tree.key, &workspace.cwd))
        .then_some(Checkout::Main(&tree.key))
}

/// Rows on the main checkout nest under the repository. Rows on a linked
/// checkout nest under its first space, even with no main checkout open.
#[derive(Debug, Default)]
pub(crate) struct SharedCheckouts {
    later: HashSet<usize>,
    linked: HashMap<usize, Vec<usize>>,
}

impl SharedCheckouts {
    pub(crate) fn of(workspaces: &[Workspace]) -> Self {
        let mut first = HashMap::new();
        let mut shared = Self::default();
        for (index, workspace) in workspaces.iter().enumerate() {
            let Some(key) = checkout(workspace) else {
                continue;
            };
            let head = *first.entry(key).or_insert(index);
            if head != index {
                shared.later.insert(index);
                if crate::worktree_identity::is_linked(workspace) {
                    shared.linked.entry(head).or_default().push(index);
                }
            }
        }
        shared
    }

    pub(crate) fn has_linked_groups(&self) -> bool {
        !self.linked.is_empty()
    }

    pub(crate) fn linked_followers(&self, index: usize) -> &[usize] {
        self.linked.get(&index).map_or(&[], Vec::as_slice)
    }

    /// Whether `index` is a later workspace on a checkout another one already
    /// stands for, which the sidebar lists under that one.
    pub(crate) fn is_later(&self, index: usize) -> bool {
        self.later.contains(&index)
    }
}

/// What a row says about the checkout it shares, and the name of the
/// workspace it shares it with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) sharing: Sharing,
    /// For a contended row, another workspace whose agent works there now;
    /// otherwise a different space on the checkout.
    pub(crate) partner: String,
}

/// Sharing across every session of one host: Herdr 1's workspaces and the
/// ones the app keeps for herdr-core open the same folders, so a workspace of
/// one can share a checkout with a workspace of the other.
#[derive(Debug, Default)]
pub(crate) struct HostSharing {
    /// By session, in `Sessions::each` order, then by workspace.
    marks: Vec<Vec<Option<Mark>>>,
}

impl HostSharing {
    pub(crate) fn of(sessions: &crate::session_model::Sessions) -> Self {
        Self::of_sessions(sessions.each())
    }

    pub(crate) fn of_sessions<'a>(sessions: impl IntoIterator<Item = &'a Session>) -> Self {
        let sessions: Vec<&Session> = sessions.into_iter().collect();
        // Each checkout's workspaces, as (session, index), first to last.
        let mut checkouts = HashMap::<Checkout<'_>, Vec<(usize, usize)>>::new();
        for (number, session) in sessions.iter().enumerate() {
            for (index, workspace) in session.workspaces.iter().enumerate() {
                if let Some(key) = checkout(workspace) {
                    checkouts.entry(key).or_default().push((number, index));
                }
            }
        }
        let workspace = |(number, index): (usize, usize)| &sessions[number].workspaces[index];
        // A workspace's status shows its most pressing agent, so a blocked
        // agent would hide a working one beside it: ask the agents.
        let working = |(number, index): (usize, usize)| {
            let session = sessions[number];
            let workspace = &session.workspaces[index];
            workspace.status == AgentStatus::Working
                || session.agents.iter().any(|agent| {
                    agent.workspace == workspace.id && agent.status == AgentStatus::Working
                })
        };
        let name = |member: (usize, usize)| {
            crate::notifications::safe_text(
                crate::sidebar::workspace_label(workspace(member), true),
                80,
            )
        };
        let mut marks: Vec<Vec<Option<Mark>>> = sessions
            .iter()
            .map(|session| vec![None; session.workspaces.len()])
            .collect();
        for (key, members) in checkouts
            .into_iter()
            .filter(|(_, members)| members.len() > 1)
        {
            let busy: Vec<(usize, usize)> = members
                .iter()
                .copied()
                .filter(|&member| working(member))
                .collect();
            for (position, &member) in members.iter().enumerate() {
                let other = busy.iter().copied().find(|&other| other != member);
                let mark = match other.filter(|_| busy.contains(&member)) {
                    Some(other) => Some(Mark {
                        sharing: Sharing::Contended,
                        partner: name(other),
                    }),
                    None => (position > 0 || matches!(key, Checkout::Linked(..))).then(|| Mark {
                        sharing: Sharing::Quiet,
                        partner: name(if position == 0 {
                            members[1]
                        } else {
                            members[0]
                        }),
                    }),
                };
                marks[member.0][member.1] = mark;
            }
        }
        Self { marks }
    }

    /// What the row of workspace `index` in session `number` says, if it
    /// shares its checkout.
    pub(crate) fn mark(&self, number: usize, index: usize) -> Option<&Mark> {
        self.marks.get(number)?.get(index)?.as_ref()
    }

    /// [`Self::mark`] for the workspace with `id` kept by `keeper`.
    pub(crate) fn mark_of(
        &self,
        sessions: &crate::session_model::Sessions,
        keeper: sheprd_session::Keeper,
        id: &str,
    ) -> Option<&Mark> {
        sessions
            .keyed()
            .enumerate()
            .filter(|(_, (kept, _))| *kept == keeper)
            .find_map(|(number, (_, session))| {
                let index = session.workspaces.iter().position(|w| w.id == id)?;
                self.mark(number, index)
            })
    }
}

#[cfg(test)]
mod tests;
