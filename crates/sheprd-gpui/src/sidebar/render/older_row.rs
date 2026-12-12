//! The "N older" row a repository group ends with when some of its linked
//! worktrees have been left alone for a week (see `sidebar::older`).

use super::nesting::Place;
use crate::accessibility::expandable;
use crate::{
    SheprdWindow,
    direction::Logical,
    i18n::fl,
    project_activity::DeviceActivity,
    sidebar::{
        cell::{Fold, RowContext, RowLayout},
        label_text,
        older::{self, Entry, Folded, OlderFold},
        row::{Elbow, RowTree, guide, tree_gutter},
    },
};
use gpui::{prelude::*, *};
use sheprd_session::Workspace;
use std::collections::HashSet;

impl SheprdWindow {
    /// `entries` with each group's dormant worktrees behind its fold. Nothing
    /// folds without `activity`, as for a folded or remote device.
    pub(in crate::sidebar) fn fold_older_rows(
        &self,
        endpoint_id: &str,
        workspaces: &[Workspace],
        entries: Vec<Entry>,
        activity: Option<&DeviceActivity<'_>>,
        collapsed: &HashSet<String>,
        cx: &App,
    ) -> Folded {
        let Some(activity) = activity else {
            return Folded {
                entries,
                folds: Vec::new(),
            };
        };
        older::fold(
            entries,
            workspaces,
            |index| {
                let workspace = &workspaces[index];
                let retained = self.is_closed_project_row(endpoint_id, &workspace.id, cx);
                // The device's active paths already cover the focused row.
                activity.dormant(workspace, retained, false, workspace.status)
            },
            collapsed,
        )
    }

    /// The fold row itself: a child of its repository on the tree, its
    /// arrow where a worktree's status dot sits.
    pub(super) fn older_row(
        &self,
        endpoint_id: &str,
        fold: &OlderFold,
        place: Place,
        rows: &dyn RowLayout,
        row_cx: &RowContext<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (theme, font, look) = (&self.theme, row_cx.font, row_cx.look);
        let parent_cx = row_cx;
        // A hub child's worktrees step in one more, as their rows do.
        let row_cx = RowContext {
            nest: row_cx.nest + f32::from(fold.depth.saturating_sub(1)) * rows.child_step(row_cx),
            ..*row_cx
        };
        let gutter = tree_gutter(&row_cx);
        let id = format!("older-{endpoint_id}-{}", fold.key);
        let label: SharedString = fl!("sidebar-older-worktrees", count = fold.count).into();
        let toggle_endpoint = endpoint_id.to_owned();
        let key = fold.key.clone();
        let (expand_endpoint, expand_key) = (toggle_endpoint.clone(), key.clone());
        let guide_key = format!("older-{endpoint_id}-{}", fold.key);
        // A hub's trunk passes a nested fold row on to the hub's next child,
        // as it passes that repository's worktree rows.
        let pass = place
            .passing
            .then(|| rows.trunk_below(&format!("pass-{guide_key}"), RowTree::Child, parent_cx))
            .flatten();
        let (muted, foreground, hover) = (theme.muted, theme.foreground, theme.active);
        let row = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone());
        let row = expandable(
            self.sidebar_button(row, label.clone()),
            fold.shown,
            cx.entity().downgrade(),
            move |this, _, cx| this.toggle_repository(&expand_endpoint, &expand_key, cx),
        );
        row.relative()
            .flex_none()
            .w_full()
            .ps(px(gutter.0 + gutter.1))
            .pe(px(look.content_x()))
            .py(px(look.row_padding()))
            .flex()
            .items_center()
            .gap(px(look.density.gap()))
            .cursor_pointer()
            .text_size(px((font.size * 0.9).max(9.)))
            .text_color(rgb(muted))
            .hover(move |style| style.bg(rgb(hover)).text_color(rgb(foreground)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_repository(&toggle_endpoint, &key, cx);
            }))
            .children(pass)
            .children(guide(
                &guide_key,
                place.tree,
                gutter,
                Elbow::Middle,
                &row_cx,
            ))
            .child(label_text(Fold::glyph(!fold.shown)))
            .child(div().min_w_0().truncate().child(label))
    }
}

/// Each entry's place on the tree, and each fold row's guide, with the fold
/// rows counted as children so the trunk runs on through them.
pub(super) fn places(entries: &[Entry], folds: &[OlderFold]) -> (Vec<Place>, Vec<Place>) {
    let mut depths = Vec::with_capacity(entries.len() + folds.len());
    let mut is_fold = Vec::with_capacity(depths.capacity());
    let mut pending = folds.iter().peekable();
    for (position, entry) in entries.iter().enumerate() {
        while let Some(fold) = pending.next_if(|fold| fold.before == position) {
            depths.push(fold.depth);
            is_fold.push(true);
        }
        depths.push(entry.1);
        is_fold.push(false);
    }
    for fold in pending {
        depths.push(fold.depth);
        is_fold.push(true);
    }
    let (mut rows, mut trees) = (Vec::new(), Vec::new());
    for (place, fold) in super::nesting::places(&depths).into_iter().zip(is_fold) {
        if fold {
            trees.push(place);
        } else {
            rows.push(place);
        }
    }
    (rows, trees)
}

#[cfg(test)]
mod tests {
    use super::{OlderFold, RowTree, places};

    #[test]
    fn the_trunk_runs_through_a_fold_row_to_the_worktrees_it_shows() {
        let entries = [(0, 0, None), (1, 1, None), (2, 1, None), (3, 1, None)];
        let fold = |before| OlderFold {
            before,
            key: "older-shown:repo".into(),
            count: 2,
            depth: 1,
            shown: before == 2,
        };
        let (rows, trees) = places(&entries, &[fold(2)]);
        assert_eq!(rows[1].tree, RowTree::Child);
        assert_eq!(
            trees.iter().map(|p| p.tree).collect::<Vec<_>>(),
            [RowTree::Child]
        );
        assert_eq!(rows[3].tree, RowTree::LastChild);
        let (rows, trees) = places(&entries[..2], &[fold(2)]);
        assert_eq!(rows[1].tree, RowTree::Child);
        assert_eq!(
            trees.iter().map(|p| p.tree).collect::<Vec<_>>(),
            [RowTree::LastChild]
        );
    }

    #[test]
    fn a_hubs_trunk_passes_a_nested_fold_row_on_to_its_next_child() {
        // hub / repo / worktree / fold / next repo.
        let entries = [(0, 0, None), (1, 1, None), (2, 2, None), (3, 1, None)];
        let fold = OlderFold {
            before: 3,
            key: "older-shown:repo".into(),
            count: 2,
            depth: 2,
            shown: false,
        };
        let (rows, folds) = places(&entries, &[fold]);
        assert!(rows[2].passing);
        assert_eq!(folds[0].tree, RowTree::LastChild);
        assert!(folds[0].passing);
    }
}
