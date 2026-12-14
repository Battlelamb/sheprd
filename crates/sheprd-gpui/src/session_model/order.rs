//! The order the user gave a host's rows across both keepers. Herdr 1's
//! daemon orders its workspaces and the app orders the ones it keeps for
//! Herdr 2, but neither can place a row among the other's. Dragging a row
//! past the other keeper's rows saves the whole list's order here, on this
//! computer, and [`super::Sessions::merged`] interleaves the two lists by it.

use sheprd_session::Workspace;
use std::{collections::HashMap, sync::Arc};

/// Each row's place in the saved order, by workspace id. Empty when the
/// user never mixed the two keepers' rows on this host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Order(Arc<HashMap<String, usize>>);

impl Order {
    pub(crate) fn new<'a>(ids: impl IntoIterator<Item = &'a str>) -> Self {
        Self(Arc::new(
            ids.into_iter()
                .enumerate()
                .map(|(rank, id)| (id.to_owned(), rank))
                .collect(),
        ))
    }

    pub(crate) fn rank(&self, workspace: &Workspace) -> Option<usize> {
        self.0.get(&workspace.id).copied()
    }

    /// Whether `right` lists before `left` by the saved order alone: both
    /// placed, `right` first. `None` when either is not placed.
    pub(crate) fn before(&self, left: &Workspace, right: &Workspace) -> Option<bool> {
        Some(self.rank(right)? < self.rank(left)?)
    }

    /// `herdr_1`'s rows and then `app`'s, merged by the saved order. Each
    /// keeper's own order always stands, so a move either makes shows here
    /// as made. A row not in the saved order, such as one opened since,
    /// stays with the rows of its keeper it follows: a Herdr 1 row never
    /// waits for an app row, and a new app row lists after Herdr 1's.
    pub(crate) fn merge(&self, herdr_1: Vec<Workspace>, app: &[Workspace]) -> Vec<Workspace> {
        let mut merged = Vec::with_capacity(herdr_1.len() + app.len());
        let mut right = app.iter().peekable();
        for left in herdr_1 {
            while let Some(next) = right.next_if(|next| self.before(&left, next) == Some(true)) {
                merged.push(next.clone());
            }
            merged.push(left);
        }
        merged.extend(right.cloned());
        merged
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
