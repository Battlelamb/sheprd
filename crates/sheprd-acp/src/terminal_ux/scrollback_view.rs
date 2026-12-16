//! Local scrollback and copy mode (`Prefix + [`) powered by `sheprd-terminal`
//! over the terminal's disk `RingLog` (or `Op::CaptureTerminal` over SSH).

use std::{
    io::{Write, stdout},
    path::Path,
    time::Duration,
};

use anyhow::Result;
use base64::Engine;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use sheprd_daemon::{
    protocol::{Op, ReplyBody, TerminalId},
    scrollback::RingLog,
};

use super::{switcher::model::render_terminal_lines, transport::HostClient};

const REMOTE_SCROLLBACK_LIMIT: usize = 2 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(30);

/// Opens interactive scrollback / copy mode for `terminal_id`.
pub(crate) fn run(host: &mut HostClient, terminal_id: &TerminalId) -> Result<()> {
    let raw = load_scrollback_bytes(host, terminal_id);
    let (cols, rows) = crossterm::terminal::size().unwrap_or((120, 40));
    let lines = render_terminal_lines(&raw, cols, rows, None);

    let mut state = ScrollbackState::new(lines);
    let mut terminal = ratatui::try_init()?;

    let result = loop {
        let viewport_height = usize::from(terminal.size()?.height.saturating_sub(3)).max(1);
        state.clamp(viewport_height);

        terminal.draw(|frame| draw_scrollback(frame, terminal_id.as_str(), &state))?;

        if !event::poll(POLL_INTERVAL)? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        state.notice = None;

        if state.searching {
            match key.code {
                KeyCode::Esc => {
                    state.searching = false;
                }
                KeyCode::Enter => {
                    state.searching = false;
                    state.jump_search(true);
                }
                KeyCode::Backspace => {
                    state.search_query.pop();
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    state.search_query.push(ch);
                }
                _ => {}
            }
            continue;
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => break Ok(()),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break Ok(()),
            KeyCode::Up | KeyCode::Char('k') => state.move_cursor(-1, viewport_height),
            KeyCode::Down | KeyCode::Char('j') => state.move_cursor(1, viewport_height),
            KeyCode::PageUp => {
                state.move_cursor(-(viewport_height as isize / 2).max(1), viewport_height);
            }
            KeyCode::PageDown => {
                state.move_cursor((viewport_height as isize / 2).max(1), viewport_height);
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.move_cursor(-(viewport_height as isize / 2).max(1), viewport_height);
            }
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.move_cursor((viewport_height as isize / 2).max(1), viewport_height);
            }
            KeyCode::Char('g') | KeyCode::Home => {
                state.cursor = 0;
                state.ensure_visible(viewport_height);
            }
            KeyCode::Char('G') | KeyCode::End => {
                state.cursor = state.lines.len().saturating_sub(1);
                state.ensure_visible(viewport_height);
            }
            KeyCode::Char('/') => {
                state.searching = true;
                state.search_query.clear();
            }
            KeyCode::Char('n') => state.jump_search(true),
            KeyCode::Char('N') => state.jump_search(false),
            KeyCode::Char('v') => {
                state.anchor = if state.anchor.is_some() {
                    None
                } else {
                    Some(state.cursor)
                };
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                let copied = state.selected_text();
                if !copied.is_empty() {
                    emit_osc52_copy(&copied);
                    let line_count = copied.lines().count().max(1);
                    state.notice = Some(format!("Copied {line_count} line(s) via OSC 52."));
                    state.anchor = None;
                }
            }
            _ => {}
        }
    };

    ratatui::restore();
    result
}

/// Pure scrollback viewer state (testable without a TTY).
pub(crate) struct ScrollbackState {
    pub lines: Vec<String>,
    pub cursor: usize,
    pub top: usize,
    pub anchor: Option<usize>,
    pub searching: bool,
    pub search_query: String,
    pub notice: Option<String>,
}

impl ScrollbackState {
    pub(crate) fn new(lines: Vec<String>) -> Self {
        let cursor = lines.len().saturating_sub(1);
        Self {
            lines,
            cursor,
            top: 0,
            anchor: None,
            searching: false,
            search_query: String::new(),
            notice: None,
        }
    }

    pub(crate) fn clamp(&mut self, viewport_height: usize) {
        if self.lines.is_empty() {
            self.cursor = 0;
            self.top = 0;
            return;
        }
        let last = self.lines.len() - 1;
        if self.cursor > last {
            self.cursor = last;
        }
        self.ensure_visible(viewport_height);
    }

    pub(crate) fn move_cursor(&mut self, delta: isize, viewport_height: usize) {
        if self.lines.is_empty() {
            return;
        }
        let next = self.cursor.saturating_add_signed(delta);
        self.cursor = next.min(self.lines.len() - 1);
        self.ensure_visible(viewport_height);
    }

    pub(crate) fn ensure_visible(&mut self, viewport_height: usize) {
        let height = viewport_height.max(1);
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor >= self.top + height {
            self.top = self.cursor + 1 - height;
        }
    }

    pub(crate) fn selection_range(&self) -> (usize, usize) {
        let anchor = self.anchor.unwrap_or(self.cursor);
        if anchor <= self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        }
    }

    pub(crate) fn selected_text(&self) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        let (start, end) = self.selection_range();
        let end = end.min(self.lines.len() - 1);
        self.lines[start..=end].join("\n")
    }

    pub(crate) fn jump_search(&mut self, forward: bool) {
        let needle = self.search_query.to_ascii_lowercase();
        if needle.is_empty() || self.lines.is_empty() {
            return;
        }
        let total = self.lines.len();
        for step in 1..=total {
            let idx = if forward {
                (self.cursor + step) % total
            } else {
                (self.cursor + total - (step % total)) % total
            };
            if self.lines[idx].to_ascii_lowercase().contains(&needle) {
                self.cursor = idx;
                return;
            }
        }
        self.notice = Some(format!("Pattern not found: {}", self.search_query));
    }
}

fn load_scrollback_bytes(host: &mut HostClient, terminal_id: &TerminalId) -> Vec<u8> {
    if let Some(dir) = host.local_scrollback_dir(terminal_id)
        && let Some(bytes) = read_local_ring_log(&dir)
    {
        return bytes;
    }
    match host.call(Op::CaptureTerminal {
        id: terminal_id.clone(),
        max_bytes: Some(REMOTE_SCROLLBACK_LIMIT),
    }) {
        Ok(ReplyBody::Capture { bytes }) => bytes,
        _ => Vec::new(),
    }
}

fn read_local_ring_log(dir: &Path) -> Option<Vec<u8>> {
    if !dir.exists() {
        return None;
    }
    let ring = RingLog::open(dir).ok()?;
    ring.read_all().ok()
}

fn emit_osc52_copy(text: &str) {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let mut out = stdout();
    let _ = write!(out, "\x1b]52;c;{encoded}\x07");
    let _ = out.flush();
}

fn draw_scrollback(frame: &mut Frame<'_>, id: &str, state: &ScrollbackState) {
    let area = frame.area();
    let [body_area, footer_area] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);

    let title = format!(
        " Copy Mode · {} · line {}/{} ",
        id,
        if state.lines.is_empty() {
            0
        } else {
            state.cursor + 1
        },
        state.lines.len()
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow))
        .title(title);

    let inner_height = usize::from(body_area.height.saturating_sub(2)).max(1);
    let (sel_start, sel_end) = state.selection_range();
    let visible_lines: Vec<Line<'_>> = if state.lines.is_empty() {
        vec![Line::from(Span::styled(
            "(scrollback is empty)",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        state
            .lines
            .iter()
            .enumerate()
            .skip(state.top)
            .take(inner_height)
            .map(|(idx, text)| {
                let in_selection = state.anchor.is_some() && idx >= sel_start && idx <= sel_end;
                let is_cursor = idx == state.cursor;
                let style = if is_cursor {
                    Style::default()
                        .bg(Color::Rgb(45, 65, 95))
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else if in_selection {
                    Style::default().bg(Color::Rgb(35, 50, 72)).fg(Color::White)
                } else {
                    Style::default()
                };
                Line::from(Span::styled(text.as_str(), style))
            })
            .collect()
    };

    frame.render_widget(Paragraph::new(visible_lines).block(block), body_area);

    let footer = if state.searching {
        Line::from(Span::styled(
            format!(" /{}▏", state.search_query),
            Style::default().fg(Color::Cyan),
        ))
    } else if let Some(notice) = &state.notice {
        Line::from(Span::styled(
            format!(" {notice}"),
            Style::default().fg(Color::Green),
        ))
    } else {
        Line::from(Span::styled(
            " j/k scroll · PgUp/PgDn · g/G top/bottom · / search · n/N next · v select · y copy · q exit",
            Style::default().fg(Color::DarkGray),
        ))
    };
    frame.render_widget(Paragraph::new(footer), footer_area);
}
