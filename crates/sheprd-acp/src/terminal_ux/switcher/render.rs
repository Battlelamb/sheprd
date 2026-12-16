//! Ratatui rendering for the interactive fuzzy switcher TUI.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
};
use sheprd_chat_protocol::Agent;

use super::model::{BadgeKind, DisplayEntry, SwitcherModel};

/// Active UI mode inside the fuzzy switcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SwitcherMode {
    /// Normal navigation: single-letter hotkeys (`n`, `a`, `r`, `k`, `q`) active.
    Normal,
    /// Typing into the fuzzy search bar (`/`).
    Filter,
    /// Inline agent picker modal triggered by `a`.
    PickAgent {
        agents: Vec<(Agent, bool)>,
        selected: usize,
    },
    /// Inline rename input modal triggered by `r`.
    Rename { input: String },
}

/// Snapshot of view state passed into [`draw`].
pub(crate) struct RenderState<'a> {
    pub model: &'a SwitcherModel,
    pub mode: &'a SwitcherMode,
    pub host_label: &'a str,
    pub prefix_label: &'a str,
    pub preview_title: &'a str,
    pub preview_lines: &'a [String],
    pub notice: Option<&'a str>,
}

pub(crate) fn draw(frame: &mut Frame<'_>, state: &RenderState<'_>) {
    let area = frame.area();
    let [search_area, body_area, footer_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .areas(area);

    draw_search_bar(frame, search_area, state);

    let show_preview = body_area.width >= 72;
    if show_preview {
        let [list_area, preview_area] =
            Layout::horizontal([Constraint::Percentage(46), Constraint::Percentage(54)])
                .areas(body_area);
        draw_session_list(frame, list_area, state.model);
        draw_preview(
            frame,
            preview_area,
            state.preview_title,
            state.preview_lines,
        );
    } else {
        draw_session_list(frame, body_area, state.model);
    }

    draw_footer(frame, footer_area, state);

    match state.mode {
        SwitcherMode::PickAgent { agents, selected } => {
            draw_agent_picker(frame, area, agents, *selected);
        }
        SwitcherMode::Rename { input } => {
            draw_rename_modal(frame, area, input);
        }
        SwitcherMode::Normal | SwitcherMode::Filter => {}
    }
}

fn draw_search_bar(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>) {
    let filtering = matches!(state.mode, SwitcherMode::Filter);
    let border_style = if filtering {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let title = format!(
        " sheprd ({}) · {} session(s) ",
        state.host_label,
        state.model.items().len()
    );
    let prompt_span = if filtering {
        Span::styled(
            "/ ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled("⌕ ", Style::default().fg(Color::DarkGray))
    };
    let query_span = if state.model.query().is_empty() && !filtering {
        Span::styled(
            "Press / to fuzzy filter sessions, workspaces, branches…",
            Style::default().fg(Color::DarkGray),
        )
    } else if filtering {
        Span::raw(format!("{}▏", state.model.query()))
    } else {
        Span::styled(state.model.query(), Style::default().fg(Color::White))
    };

    let bar = Paragraph::new(Line::from(vec![prompt_span, query_span])).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(border_style)
            .title(title),
    );
    frame.render_widget(bar, area);
}

fn draw_session_list(frame: &mut Frame<'_>, area: Rect, model: &SwitcherModel) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(" Sessions ");

    if model.display_entries().is_empty() {
        let message = if model.items().is_empty() {
            "No sessions yet.\n\nPress `n` to start a shell or `a` to start an agent chat."
        } else {
            "No sessions match your filter.\n\nPress Esc to clear the filter."
        };
        let empty = Paragraph::new(message)
            .style(Style::default().fg(Color::DarkGray))
            .wrap(Wrap { trim: true })
            .block(block);
        frame.render_widget(empty, area);
        return;
    }

    let inner_height = usize::from(area.height.saturating_sub(2)).max(1);
    let selected_match = model.selected_match_index();
    let selected_visual_row = model
        .display_entries()
        .iter()
        .position(|entry| matches!(entry, DisplayEntry::Session(idx) if *idx == selected_match))
        .unwrap_or(0);

    // Keep the selected row comfortably inside the visible viewport.
    let scroll_top = if selected_visual_row >= inner_height {
        selected_visual_row + 1 - inner_height
    } else {
        0
    };

    let items: Vec<ListItem<'_>> = model
        .display_entries()
        .iter()
        .skip(scroll_top)
        .take(inner_height)
        .map(|entry| match entry {
            DisplayEntry::WorkspaceHeader {
                label,
                branch,
                count,
            } => {
                let mut spans = vec![Span::styled(
                    format!("▸ {label}"),
                    Style::default()
                        .fg(Color::Blue)
                        .add_modifier(Modifier::BOLD),
                )];
                if let Some(branch) = branch {
                    spans.push(Span::styled(
                        format!("  {branch}"),
                        Style::default().fg(Color::Magenta),
                    ));
                }
                spans.push(Span::styled(
                    format!("  ({count})"),
                    Style::default().fg(Color::DarkGray),
                ));
                ListItem::new(Line::from(spans))
            }
            DisplayEntry::Session(match_idx) => {
                let item_idx = model.matched_indices()[*match_idx];
                let row = &model.items()[item_idx];
                let is_selected = *match_idx == selected_match;
                let marker = if is_selected { "▶ " } else { "  " };
                let badge_style = style_for_badge(row.badge_kind);
                let name_style = if is_selected {
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                };
                let line = Line::from(vec![
                    Span::styled(
                        marker,
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{:10} ", row.badge_text), badge_style),
                    Span::styled(row.display_name.clone(), name_style),
                    Span::styled(
                        format!("  {}", row.subtitle),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]);
                let item = ListItem::new(line);
                if is_selected {
                    item.style(Style::default().bg(Color::Rgb(32, 42, 58)))
                } else {
                    item
                }
            }
        })
        .collect();

    let list = List::new(items).block(block);
    frame.render_widget(list, area);
}

fn draw_preview(frame: &mut Frame<'_>, area: Rect, title: &str, lines: &[String]) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(format!(" {title} "));

    let inner_height = usize::from(area.height.saturating_sub(2)).max(1);
    let visible: Vec<Line<'_>> = if lines.is_empty() {
        vec![Line::from(Span::styled(
            "(no output yet)",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        let start = lines.len().saturating_sub(inner_height);
        lines[start..]
            .iter()
            .map(|text| Line::from(text.as_str()))
            .collect()
    };

    let widget = Paragraph::new(visible)
        .wrap(Wrap { trim: false })
        .block(block);
    frame.render_widget(widget, area);
}

fn draw_footer(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>) {
    let line = if let Some(notice) = state.notice {
        Line::from(Span::styled(
            format!(" {notice}"),
            Style::default().fg(Color::Yellow),
        ))
    } else if matches!(state.mode, SwitcherMode::Filter) {
        Line::from(Span::styled(
            " Filter: type to fuzzy search · ↑/↓ move · Enter attach · Esc clear/back",
            Style::default().fg(Color::Cyan),
        ))
    } else {
        Line::from(Span::styled(
            format!(
                " Enter attach · / filter · n shell · a chat · r rename · k kill · q quit · prefix {}",
                state.prefix_label
            ),
            Style::default().fg(Color::DarkGray),
        ))
    };
    frame.render_widget(Paragraph::new(line), area);
}

fn draw_agent_picker(frame: &mut Frame<'_>, area: Rect, agents: &[(Agent, bool)], selected: usize) {
    let height = u16::try_from(agents.len() + 4)
        .unwrap_or(14)
        .min(area.height);
    let popup = centered_rect(44, height, area);
    frame.render_widget(Clear, popup);

    let items: Vec<ListItem<'_>> = agents
        .iter()
        .enumerate()
        .map(|(i, (agent, installed))| {
            let marker = if i == selected { "▶ " } else { "  " };
            let status = if *installed { "installed" } else { "not found" };
            let status_color = if *installed {
                Color::Green
            } else {
                Color::DarkGray
            };
            let line = Line::from(vec![
                Span::styled(marker, Style::default().fg(Color::Cyan)),
                Span::styled(
                    format!("{:12} ", agent.name()),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(status, Style::default().fg(status_color)),
            ]);
            let item = ListItem::new(line);
            if i == selected {
                item.style(Style::default().bg(Color::Rgb(32, 42, 58)))
            } else {
                item
            }
        })
        .collect();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .title(" New Chat · Pick Agent (Enter/Esc) "),
    );
    frame.render_widget(list, popup);
}

fn draw_rename_modal(frame: &mut Frame<'_>, area: Rect, input: &str) {
    let popup = centered_rect(50, 5, area);
    frame.render_widget(Clear, popup);
    let body = Paragraph::new(Line::from(vec![
        Span::raw(input),
        Span::styled("▏", Style::default().fg(Color::Cyan)),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .title(" Rename Session (Enter save · Esc cancel) "),
    );
    frame.render_widget(body, popup);
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(area.height.saturating_sub(h) / 2),
            Constraint::Length(h),
            Constraint::Min(0),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(area.width.saturating_sub(w) / 2),
            Constraint::Length(w),
            Constraint::Min(0),
        ])
        .split(vertical[1]);
    horizontal[1]
}

fn style_for_badge(kind: BadgeKind) -> Style {
    match kind {
        BadgeKind::Working => Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
        BadgeKind::Approval => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
        BadgeKind::Resuming => Style::default().fg(Color::Cyan),
        BadgeKind::Idle => Style::default().fg(Color::Gray),
        BadgeKind::Shell => Style::default().fg(Color::Blue),
        BadgeKind::Exited => Style::default().fg(Color::DarkGray),
        BadgeKind::Crashed => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
    }
}
