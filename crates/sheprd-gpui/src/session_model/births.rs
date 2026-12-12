//! When each linked worktree on this computer was made, so the sidebar lists
//! a repository's worktrees in the order they were made whichever backend
//! keeps each: Herdr 1 and the app each keep theirs in that order, but the
//! merged list would otherwise show all of Herdr 1's before any of the app's.

use super::Order;
use sheprd_session::{Keeper, Workspace};
use std::{collections::HashMap, sync::Arc, time::SystemTime};

/// Linked worktrees' creation times, by workspace folder. Empty for a host
/// whose folders this computer cannot read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Births(Arc<HashMap<String, SystemTime>>);

impl Births {
    pub(crate) fn new(known: HashMap<String, SystemTime>) -> Self {
        Self(Arc::new(known))
    }

    #[cfg(test)]
    pub(crate) fn knows(&self, cwd: &str) -> bool {
        self.0.contains_key(cwd)
    }

    fn of(&self, workspace: &Workspace) -> Option<SystemTime> {
        self.0.get(&workspace.cwd).copied()
    }

    /// Reorders the linked worktrees of each repository in `workspaces`
    /// that both keepers hold, so the two keepers' worktrees interleave by
    /// when each was made. Each keeper's own order stands, as the user may
    /// have arranged it, and so does every other row: only the places those
    /// worktrees already hold are refilled. Two worktrees the user placed
    /// among each other ([`Order`]) keep that order; a worktree whose time
    /// is unknown keeps Herdr 1's first.
    pub(crate) fn interleave(&self, workspaces: &mut [Workspace], order: &Order) {
        if self.0.is_empty() {
            return;
        }
        let mut repositories = HashMap::<String, (Vec<usize>, Vec<usize>)>::new();
        for (index, workspace) in workspaces.iter().enumerate() {
            if let Some(tree) = workspace.worktree.as_ref().filter(|tree| tree.linked) {
                let (herdr_1, app) = repositories.entry(tree.key.clone()).or_default();
                match workspace.keeper {
                    Keeper::Herdr1 => herdr_1.push(index),
                    Keeper::App => app.push(index),
                }
            }
        }
        for (herdr_1, app) in repositories.into_values() {
            if herdr_1.is_empty() || app.is_empty() {
                continue;
            }
            let mut places: Vec<usize> = herdr_1.iter().chain(&app).copied().collect();
            places.sort_unstable();
            let order = self.merge(workspaces, &herdr_1, &app, order);
            if places == order {
                continue;
            }
            let moved: Vec<Workspace> = order.iter().map(|&i| workspaces[i].clone()).collect();
            for (place, workspace) in places.into_iter().zip(moved) {
                workspaces[place] = workspace;
            }
        }
    }

    /// The indexes of `herdr_1` and `app`, each in its own order, merged by
    /// the user's order where it places both, else by creation time.
    fn merge(
        &self,
        workspaces: &[Workspace],
        herdr_1: &[usize],
        app: &[usize],
        placed: &Order,
    ) -> Vec<usize> {
        let (mut left, mut right) = (herdr_1.iter().peekable(), app.iter().peekable());
        let mut order = Vec::with_capacity(herdr_1.len() + app.len());
        loop {
            let next = match (left.peek(), right.peek()) {
                (Some(&&a), Some(&&b)) => {
                    let (a, b) = (&workspaces[a], &workspaces[b]);
                    let first = placed.before(a, b).unwrap_or_else(
                        || matches!((self.of(a), self.of(b)), (Some(a), Some(b)) if b < a),
                    );
                    if first { right.next() } else { left.next() }
                }
                (Some(_), None) => left.next(),
                (None, Some(_)) => right.next(),
                (None, None) => break,
            };
            order.extend(next.copied());
        }
        order
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
