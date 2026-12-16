//! Where each listed workspace sits in the tree: its own guide, and whether
//! its parent's guide runs on past it to a later sibling. Depths come from
//! `visible_workspace_rows`: a linked worktree of a folder hub's child sits a
//! step under that child, so the hub's trunk has to pass through it.

use crate::sidebar::row::RowTree;

/// A space under a shared worktree inside a folder hub can have both
/// the hub and repository guides passing through its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) tree: RowTree,
    pub(super) passing: bool,
    pub(super) inner_passing: bool,
}

/// Each row's place, for rows at `depths` in display order. A row ends its
/// group when no later row at its own depth follows before a shallower one.
pub(super) fn places(depths: &[u8]) -> Vec<Place> {
    let mut places = Vec::with_capacity(depths.len());
    // Whether the depth-1 row the current depth-2 rows hang from has a later
    // sibling, so its trunk runs on past them.
    let mut parent_continues = false;
    let mut inner_continues = false;
    for (position, &depth) in depths.iter().enumerate() {
        let tree = if depth == 0 {
            RowTree::None
        } else if closes(&depths[position + 1..], depth) {
            RowTree::LastChild
        } else {
            RowTree::Child
        };
        if depth <= 1 {
            parent_continues = tree == RowTree::Child;
        }
        if depth <= 2 {
            inner_continues = depth == 2 && tree == RowTree::Child;
        }
        places.push(Place {
            inner_passing: depth == 3 && inner_continues,
            tree,
            passing: depth >= 2 && parent_continues,
        });
    }
    places
}

fn closes(after: &[u8], depth: u8) -> bool {
    after
        .iter()
        .find(|&&next| next <= depth)
        .is_none_or(|&next| next < depth)
}

impl Place {
    /// Continue each ancestor's guide through the space and its details.
    pub(super) fn trunks(
        self,
        rows: &dyn crate::sidebar::cell::RowLayout,
        parent: &crate::sidebar::cell::RowContext<'_>,
        endpoint: &str,
        workspace: &str,
        suffix: &str,
    ) -> (Option<gpui::Div>, Option<gpui::Div>) {
        let outer = if self.passing {
            let key = format!("pass-{endpoint}-{workspace}{suffix}");
            rows.trunk_below(&key, RowTree::Child, parent)
        } else {
            None
        };
        let inner = if self.inner_passing {
            let key = format!("inner-pass-{endpoint}-{workspace}{suffix}");
            let nested = crate::sidebar::cell::RowContext {
                nest: parent.nest + rows.child_step(parent),
                ..*parent
            };
            rows.trunk_below(&key, RowTree::Child, &nested)
        } else {
            None
        };
        (outer, inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trees(depths: &[u8]) -> Vec<(RowTree, bool)> {
        places(depths)
            .into_iter()
            .map(|place| (place.tree, place.passing))
            .collect()
    }

    #[test]
    fn shared_worktree_continues_both_ancestor_guides_until_the_last_sibling() {
        let rows = places(&[0, 1, 2, 3, 2, 3, 1]);
        assert!(rows[3].passing && rows[3].inner_passing);
        assert!(rows[5].passing && !rows[5].inner_passing);
    }

    #[test]
    fn a_plain_group_matches_the_two_level_tree() {
        assert_eq!(
            trees(&[0, 1, 1, 0]),
            [
                (RowTree::None, false),
                (RowTree::Child, false),
                (RowTree::LastChild, false),
                (RowTree::None, false),
            ]
        );
    }

    #[test]
    fn a_hub_childs_worktrees_nest_under_it_and_its_trunk_passes_them() {
        // code / ms-hub / two worktrees / sheprd / one worktree.
        assert_eq!(
            trees(&[0, 1, 2, 2, 1, 2]),
            [
                (RowTree::None, false),
                (RowTree::Child, false),
                (RowTree::Child, true),
                (RowTree::LastChild, true),
                (RowTree::LastChild, false),
                (RowTree::LastChild, false),
            ]
        );
    }
}
