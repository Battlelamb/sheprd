//! Herdr's own rows, after its terminal client: a status dot, the name over
//! its branch or agent, tree guides for worktrees, and the pull request on
//! the right edge. Density and style decide spacing and which lines show.

use super::super::{
    ARROW_RESERVE,
    agents::agent_labels,
    cell::{AgentRow, RowContext, RowLayout, RowState, WorkspaceRow},
    line_height,
    row::{RowIcon, RowKind, RowTree, Trailing},
    scaled,
};
use gpui::{prelude::*, *};

pub(in super::super) struct Herdr;

impl RowLayout for Herdr {
    fn workspace(&self, row: WorkspaceRow<'_>, state: RowState, cx: &RowContext<'_>) -> Div {
        let density = cx.look.density;
        let details = if row.tree == RowTree::None {
            density.workspace_details()
        } else {
            density.child_details()
        };
        let badge_lines = row
            .badge
            .as_ref()
            .map_or(0, |badge| badge.lines(&density, details));
        let text_lines = if row.lines.is_empty() {
            if details { 2 } else { 1 }
        } else {
            row.lines.len().max(badge_lines).max(1)
        };
        let (branch, status, upstream) = (row.branch().unwrap_or(""), row.status(), row.upstream());
        // A reported label takes the branch's line while the work runs.
        let progress = row.progress;
        let detail = progress
            .and_then(|progress| progress.label.as_deref())
            .unwrap_or(branch);
        let WorkspaceRow {
            label,
            inline_host,
            tree,
            icon,
            fold,
            grouped,
            badge,
            removing,
            closed,
            dormant,
            lines,
            monitors,
            ..
        } = row;
        let arrow = fold.map(|fold| {
            fold.element(cx.theme)
                .w(px(scaled(cx.font, ARROW_RESERVE) - density.gap()))
                .h(px(line_height(cx.font) * text_lines as f32))
                .text_size(px(scaled(cx.font, 16.)))
        });
        let name_with_host = [(label, true), (inline_host.unwrap_or(""), false)];
        let name: &[(&str, bool)] = if inline_host.is_some() {
            &name_with_host
        } else {
            &name_with_host[..1]
        };
        super::super::row::row(
            label,
            name,
            detail,
            RowKind::Workspace,
            status,
            cx.indicators,
            removing,
            closed,
            monitors,
            dormant,
            state,
            tree,
            grouped,
            icon,
            arrow,
            badge,
            upstream,
            progress.map(Trailing::Progress),
            &lines,
            cx,
        )
    }

    fn trunk_below(&self, key: &str, tree: RowTree, cx: &RowContext<'_>) -> Option<Div> {
        let gutter = super::super::row::tree_gutter(cx);
        super::super::row::trunk_below(key, tree, gutter, cx)
    }

    fn agent(&self, agent: AgentRow<'_>, state: RowState, cx: &RowContext<'_>) -> Div {
        let (name, detail) = agent_labels(agent.name, agent.place, cx.host, agent.pane.as_deref());
        super::super::row::row(
            &agent.key,
            &name,
            detail,
            RowKind::Agent(agent.icon),
            agent.status,
            cx.indicators,
            false,
            false,
            0,
            false,
            state,
            RowTree::None,
            false,
            RowIcon::None,
            None,
            None,
            None,
            agent.status_text.as_deref().map(Trailing::Status),
            &agent.lines,
            cx,
        )
    }
}
