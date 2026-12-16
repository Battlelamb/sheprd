//! The least a row can show: its status, its name, and its pull request's
//! number. Spacing, highlight, and headings follow the configured density and
//! style, so a narrow sidebar keeps every workspace on one line. Rows Herdr's
//! sidebar config defines take as many lines as it names, beside the same
//! status and marks.

use super::{
    super::{
        ARROW_RESERVE,
        cell::{AgentRow, RowContext, RowLayout, RowState, WorkspaceRow},
        line_height,
        row::{
            Elbow, RowKind, RowTree, TokenLook, guide, row_text, token_column, tree_gutter,
            workspace_name_color,
        },
        scaled,
        tokens::ResolvedToken,
    },
    parts::{self, Line},
};
use crate::config::Theme;
use crate::control::protocol::work::Progress;
use crate::direction::Logical;
use gpui::{prelude::*, *};

pub(in super::super) struct Minimal;

/// A row laid out by the density and style like Herdr's own: one centered
/// line, or `Some` count of configured lines whose pieces align to the first.
fn shell(
    key: &str,
    state: RowState,
    indent: f32,
    (line, lines): (Line<'_>, Option<usize>),
    progress: Option<&Progress>,
    cx: &RowContext<'_>,
) -> Div {
    let look = cx.look;
    div()
        .debug_selector(|| format!("row-{key}"))
        .relative()
        .w_full()
        .flex_none()
        .h(px(look.row_height(
            line_height(cx.font) * lines.unwrap_or(1) as f32,
        )))
        .ps(px(look.content_x() + indent))
        .row()
        .items_center()
        .cursor_pointer()
        .map(|row| look.mark(row, key, (state, cx.mark), cx.theme))
        // Under the content, so the name reads over the filled part.
        .children(
            progress.map(|progress| {
                super::super::progress::row_wash(key, progress.state, &look, cx.theme)
            }),
        )
        .child(
            line.into_div()
                .when(lines.is_some(), |line| line.items_start()),
        )
}

/// Configured lines after the row's status slot, with the status the config
/// leads with, or none. `lead` places any pieces between them.
fn configured<'a>(
    key: &'a str,
    lines: &'a [Vec<ResolvedToken>],
    (look, removing, closed, monitors): (TokenLook, bool, bool, usize),
    line: Line<'a>,
    lead: impl FnOnce(Line<'a>) -> Line<'a>,
    cx: &'a RowContext<'a>,
) -> Line<'a> {
    let mark =
        parts::configured_status(lines, look.status, (removing, closed), (key, monitors), cx);
    let line = match mark {
        Some(mark) => line.fixed(cx.indicators.width(cx.font), mark),
        None => line,
    };
    lead(line).fill_with(move |width| token_column(key, lines, look, width, cx))
}

fn name(
    key: &str,
    kind: RowKind,
    state: RowState,
    teleported: bool,
    closed: bool,
    dormant: bool,
    theme: &Theme,
) -> Div {
    let (color, weight, _) = row_text(kind, state.selected, theme);
    div()
        .debug_selector(|| format!("name-{key}"))
        .font_weight(weight)
        .text_color(rgb(workspace_name_color(
            color,
            state.selected,
            teleported,
            closed,
            dormant,
            theme,
        )))
}

impl RowLayout for Minimal {
    fn workspace(&self, row: WorkspaceRow<'_>, state: RowState, cx: &RowContext<'_>) -> Div {
        let theme = cx.theme;
        let density = cx.look.density;
        // A wider status slot moves the parent's name along, so a child steps
        // in as much further to keep its guide's room.
        let indent = cx.nest
            + if row.tree == RowTree::None {
                0.
            } else {
                density.child_indent() + cx.indicators.width(cx.font) - super::super::STATUS_WIDTH
            };
        // Uncommitted work stays off these rows, but a teleported checkout is
        // a copy left behind, so it keeps its mark, as a muted workspace keeps
        // its own. The pull request's number is all that shows of its badge.
        let teleported = row.badge.as_ref().is_some_and(|badge| badge.teleported);
        let muted = row.badge.as_ref().is_some_and(|badge| badge.muted);
        let shared = row.badge.as_ref().and_then(|badge| badge.shared.as_ref());
        let read_only = row.badge.as_ref().is_some_and(|badge| badge.read_only);
        let pr = row.badge.as_ref().and_then(|badge| badge.pr.as_ref());
        let mark = (line_height(cx.font) * 0.75).round();
        let worktree = parts::worktree(row.label, &row.icon, mark);
        let status = row.status();
        let line = Line::new(cx.look.content_width(cx.width) - indent, density.gap());
        let line = if row.lines.is_empty() {
            line.fixed(
                cx.indicators.width(cx.font),
                parts::workspace_status(
                    (row.label, row.monitors),
                    status,
                    row.removing,
                    row.closed,
                    cx,
                ),
            )
            .when_some(worktree, |line, glyph| line.fixed(mark, glyph))
            .fill(
                name(
                    row.label,
                    RowKind::Workspace,
                    state,
                    teleported,
                    row.closed,
                    row.dormant,
                    theme,
                ),
                row.label,
            )
            .when_some(row.inline_host, |line, host| {
                line.label(
                    div().text_color(rgb(theme.muted)),
                    host,
                    parts::glyph_at(cx.font, cx.font.size),
                    0.3,
                )
            })
        } else {
            configured(
                row.label,
                &row.lines,
                (
                    TokenLook {
                        kind: RowKind::Workspace,
                        status,
                        focused: state.selected,
                        teleported,
                        closed: row.closed,
                        dormant: row.dormant,
                    },
                    row.removing,
                    row.closed,
                    row.monitors,
                ),
                line,
                |line| match worktree {
                    Some(glyph) => line.fixed(mark, parts::first_line(mark, glyph, cx)),
                    None => line,
                },
                cx,
            )
        };
        let line = line
            .when(read_only, |line| {
                line.fixed(
                    mark,
                    parts::first_line(mark, parts::read_only(row.label, mark, theme), cx),
                )
            })
            .when_some(shared, |line, shared| {
                line.fixed(
                    mark,
                    parts::first_line(mark, shared.element(row.label, mark, theme), cx),
                )
            })
            .when(muted, |line| {
                line.fixed(
                    mark,
                    parts::first_line(mark, parts::muted(row.label, mark, theme), cx),
                )
            })
            .when(teleported, |line| {
                line.fixed(
                    mark,
                    parts::first_line(mark, parts::teleported(row.label, mark, theme), cx),
                )
            })
            // The amount takes the pull request's place while work runs.
            .when_some(row.progress, |line, progress| {
                let width =
                    super::super::progress::amount_width(progress.state, cx.font, cx.font.size);
                let size = (cx.font, cx.font.size);
                let amount =
                    super::super::progress::amount_text(row.label, progress.state, size, theme);
                line.fixed(width, parts::first_line(width, amount, cx))
            })
            // Kept, not shrunk: the name fills the line, and a long one must
            // ellipsize before the number gives way.
            .when_some(pr.filter(|_| row.progress.is_none()), |line, pr| {
                if row.closed
                    && let Some(url) = pr.url.clone()
                {
                    let glyph = parts::glyph_at(cx.font, cx.font.size);
                    let width = (super::super::row::visible_chars(&pr.label) as f32 * glyph)
                        .ceil()
                        .min(0.4 * (cx.look.content_width(cx.width) - indent));
                    let id = format!("pr-link-{}-{url}", row.label);
                    let badge = div().debug_selector(|| format!("pr-{}", row.label)).child(
                        div()
                            .id(SharedString::from(id))
                            .debug_selector(|| format!("pr-link-{}", row.label))
                            .h(px(line_height(cx.font)))
                            .text_color(rgb(pr.color))
                            .truncate()
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.open_url(&url);
                            })
                            .child(super::super::label_text(&pr.label)),
                    );
                    line.shrink(width, badge)
                } else {
                    line.keep(
                        div()
                            .debug_selector(|| format!("pr-{}", row.label))
                            .h(px(line_height(cx.font)))
                            .text_color(rgb(pr.color)),
                        pr.label.as_str(),
                        parts::glyph_at(cx.font, cx.font.size),
                        0.4,
                    )
                }
            })
            .when_some(row.fold, |line, fold| {
                let width = scaled(cx.font, ARROW_RESERVE) - density.gap();
                line.fixed(
                    width,
                    parts::first_line(
                        width,
                        fold.element(theme)
                            .w(px(width))
                            .text_size(px(scaled(cx.font, 16.))),
                        cx,
                    ),
                )
            });
        let lines = (!row.lines.is_empty()).then_some(row.lines.len());
        // The first line sits where Herdr's rows put it, so the tick does too.
        let look = cx.look;
        let elbow = Elbow::At(look.row_padding() + look.spacing() / 2. + line_height(cx.font) / 2.);
        shell(row.label, state, indent, (line, lines), row.progress, cx).children(guide(
            row.label,
            row.tree,
            tree_gutter(cx),
            elbow,
            cx,
        ))
    }

    fn trunk_below(&self, key: &str, tree: RowTree, cx: &RowContext<'_>) -> Option<Div> {
        super::super::row::trunk_below(key, tree, tree_gutter(cx), cx)
    }

    fn agent(&self, agent: AgentRow<'_>, state: RowState, cx: &RowContext<'_>) -> Div {
        let (theme, font) = (cx.theme, cx.font);
        let gap = cx.look.density.gap();
        let kind = RowKind::Agent(agent.icon);
        let (color, _, _) = row_text(kind, state.selected, theme);
        let size = scaled(font, 12.);
        let line = Line::new(cx.look.content_width(cx.width), gap);
        if !agent.lines.is_empty() {
            let icon = parts::first_line(size, parts::icon(agent.icon.path(), size, color), cx);
            let lines = agent.lines.len();
            let line = configured(
                &agent.key,
                &agent.lines,
                (
                    TokenLook {
                        kind,
                        status: agent.status,
                        focused: state.selected,
                        teleported: false,
                        closed: false,
                        dormant: false,
                    },
                    false,
                    false,
                    0,
                ),
                line,
                |line| line.fixed(size, icon),
                cx,
            );
            return shell(&agent.key, state, 0., (line, Some(lines)), None, cx);
        }
        let line = line
            .fixed(
                cx.indicators.width(font),
                parts::status(agent.status, false, false, cx),
            )
            .fixed(size, parts::icon(agent.icon.path(), size, color))
            .lead(
                name(&agent.key, kind, state, false, false, false, theme),
                agent.name,
                parts::glyph_at(font, font.size),
                0.4,
            )
            .when_some(agent.pane, |line, pane| {
                line.label(
                    div()
                        .debug_selector(|| format!("pane-{}", agent.key))
                        .text_color(rgb(theme.muted)),
                    pane,
                    parts::glyph_at(font, font.size),
                    0.5,
                )
            })
            .when_some(agent.status_text.as_deref(), |line, text| {
                line.keep(
                    div()
                        .debug_selector(|| format!("status-{}", agent.key))
                        .text_color(rgb(cx.indicators.word_color(agent.status))),
                    text,
                    parts::glyph_at(font, font.size),
                    0.3,
                )
            });
        shell(&agent.key, state, 0., (line, None), None, cx)
    }
}
