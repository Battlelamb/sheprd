//! Interactive fuzzy switcher TUI (`sheprd-acp` / `sheprd-acp a` / `Prefix + s`).

pub(crate) mod model;
mod render;

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use sheprd_chat_protocol::Agent;
use sheprd_daemon::protocol::{EventKind, Op, ReplyBody};

use super::{
    commands::read_chat_preview_lines,
    prefix::PrefixKey,
    transport::{HostClient, NextEvent},
};
use model::{
    SessionTarget, SwitcherModel, format_chat_preview, render_terminal_lines,
    sanitize_display_text, workspace_for_cwd,
};
use render::{RenderState, SwitcherMode};

const POLL_INTERVAL: Duration = Duration::from_millis(30);
const PREVIEW_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
const PREVIEW_MAX_BYTES: usize = 64 * 1024;
const PREVIEW_MAX_LINES: usize = 60;

/// Result returned when the user leaves the interactive switcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SwitcherOutcome {
    Attach(SessionTarget),
    NewShell {
        workspace_id: Option<String>,
        cwd: String,
    },
    NewChat {
        workspace_id: Option<String>,
        cwd: String,
        agent: Agent,
    },
    Quit,
}

/// Runs the interactive fuzzy switcher TUI over `host`.
///
/// When `preferred_target` is provided (e.g. after `Prefix + s` or `Prefix + c`
/// from an attached session), that session is pre-selected so new chats/shells
/// inherit its workspace and working directory.
pub(crate) fn run(
    host: &mut HostClient,
    prefix: PrefixKey,
    start_in_new_picker: bool,
    preferred_target: Option<SessionTarget>,
) -> Result<SwitcherOutcome> {
    let snapshot = host.list_state()?;
    let detect_git = !host.is_remote();
    let mut model = SwitcherModel::new(snapshot, detect_git);
    if let Some(target) = &preferred_target {
        model.select_target(target);
    }
    let mut mode = if start_in_new_picker {
        SwitcherMode::PickAgent {
            agents: build_agent_list(!host.is_remote()),
            selected: 0,
        }
    } else {
        SwitcherMode::Normal
    };

    let mut preview_target: Option<SessionTarget> = None;
    let mut preview_title = "Preview".to_owned();
    let mut preview_lines: Vec<String> = Vec::new();
    let mut last_preview_fetch = Instant::now() - PREVIEW_REFRESH_INTERVAL;
    let mut notice: Option<String> = None;
    let prefix_label = prefix.label();

    let mut terminal = ratatui::try_init()?;
    let outcome = loop {
        // Drain live Stream 0 state events without blocking the UI loop.
        let mut state_dirty = false;
        loop {
            match host.next_event(Duration::ZERO) {
                Ok(NextEvent::Event(ev)) => {
                    if matches!(
                        ev.kind,
                        EventKind::SpacesUpdated { .. }
                            | EventKind::TerminalUpserted(_)
                            | EventKind::TerminalRemoved { .. }
                            | EventKind::ChatUpserted(_)
                            | EventKind::ChatRemoved { .. }
                    ) {
                        state_dirty = true;
                    }
                }
                Ok(NextEvent::Reconnected) => {
                    state_dirty = true;
                    break;
                }
                Ok(NextEvent::Timeout) | Err(_) => break,
            }
        }
        if state_dirty && let Ok(fresh) = host.list_state() {
            model.update_snapshot(fresh, detect_git);
        }

        // Refresh preview pane when selection changes or on periodic tick.
        let selected_target = model.selected_row().map(|row| row.target.clone());
        let needs_preview = selected_target != preview_target
            || (selected_target.is_some()
                && last_preview_fetch.elapsed() >= PREVIEW_REFRESH_INTERVAL);
        if needs_preview {
            preview_target = selected_target.clone();
            last_preview_fetch = Instant::now();
            (preview_title, preview_lines) = fetch_preview(host, &model);
        }

        let host_label = host.host_label().to_owned();
        terminal.draw(|frame| {
            let state = RenderState {
                model: &model,
                mode: &mode,
                host_label: &host_label,
                prefix_label: &prefix_label,
                preview_title: &preview_title,
                preview_lines: &preview_lines,
                notice: notice.as_deref(),
            };
            render::draw(frame, &state);
        })?;

        if !event::poll(POLL_INTERVAL)? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        notice = None;

        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')) {
            break Ok(SwitcherOutcome::Quit);
        }

        match &mut mode {
            SwitcherMode::PickAgent { agents, selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    mode = SwitcherMode::Normal;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if !agents.is_empty() {
                        *selected = if *selected == 0 {
                            agents.len() - 1
                        } else {
                            *selected - 1
                        };
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if !agents.is_empty() {
                        *selected = (*selected + 1) % agents.len();
                    }
                }
                KeyCode::Enter => {
                    if let Some((agent, _)) = agents.get(*selected).copied() {
                        let (workspace_id, cwd) =
                            target_workspace_and_cwd(&model, host.is_remote());
                        break Ok(SwitcherOutcome::NewChat {
                            workspace_id,
                            cwd,
                            agent,
                        });
                    }
                    mode = SwitcherMode::Normal;
                }
                _ => {}
            },
            SwitcherMode::Rename { input } => match key.code {
                KeyCode::Esc => {
                    mode = SwitcherMode::Normal;
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.push(ch);
                }
                KeyCode::Enter => {
                    let new_name = input.trim().to_owned();
                    mode = SwitcherMode::Normal;
                    if let Some(row) = model.selected_row() {
                        match &row.target {
                            SessionTarget::Terminal(id) => {
                                let label = (!new_name.is_empty()).then_some(new_name);
                                match host.call(Op::UpdateTerminalMeta {
                                    id: id.clone(),
                                    boot_policy: None,
                                    label: Some(label),
                                }) {
                                    Ok(_) => {
                                        if let Ok(fresh) = host.list_state() {
                                            model.update_snapshot(fresh, detect_git);
                                        }
                                        notice = Some("Renamed shell.".to_owned());
                                    }
                                    Err(err) => {
                                        notice = Some(format!("Rename failed: {err}"));
                                    }
                                }
                            }
                            SessionTarget::Chat { .. } => {
                                notice = Some(
                                    "Chat titles are managed by the agent session.".to_owned(),
                                );
                            }
                        }
                    }
                }
                _ => {}
            },
            SwitcherMode::Filter => {
                if let Some(outcome) = handle_filter_key(&mut model, &mut mode, key) {
                    break Ok(outcome);
                }
            }
            SwitcherMode::Normal => {
                if let Some(outcome) =
                    handle_normal_key(host, &mut model, &mut mode, &mut notice, detect_git, key)
                {
                    break Ok(outcome);
                }
            }
        }
    };
    ratatui::restore();
    outcome
}

fn handle_filter_key(
    model: &mut SwitcherModel,
    mode: &mut SwitcherMode,
    key: KeyEvent,
) -> Option<SwitcherOutcome> {
    match key.code {
        KeyCode::Esc => {
            model.clear_query();
            *mode = SwitcherMode::Normal;
            None
        }
        KeyCode::Enter => model
            .selected_row()
            .map(|row| SwitcherOutcome::Attach(row.target.clone())),
        KeyCode::Up => {
            model.move_prev();
            None
        }
        KeyCode::Down => {
            model.move_next();
            None
        }
        KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.move_prev();
            None
        }
        KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.move_next();
            None
        }
        KeyCode::Backspace => {
            model.pop_query_char();
            None
        }
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.push_query_char(ch);
            None
        }
        _ => None,
    }
}

fn handle_normal_key(
    host: &mut HostClient,
    model: &mut SwitcherModel,
    mode: &mut SwitcherMode,
    notice: &mut Option<String>,
    detect_git: bool,
    key: KeyEvent,
) -> Option<SwitcherOutcome> {
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => Some(SwitcherOutcome::Quit),
        KeyCode::Enter => model
            .selected_row()
            .map(|row| SwitcherOutcome::Attach(row.target.clone())),
        KeyCode::Up => {
            model.move_prev();
            None
        }
        KeyCode::Down => {
            model.move_next();
            None
        }
        KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.move_prev();
            None
        }
        KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.move_next();
            None
        }
        KeyCode::Char('/') => {
            *mode = SwitcherMode::Filter;
            None
        }
        KeyCode::Char('n') => {
            let (workspace_id, cwd) = target_workspace_and_cwd(model, host.is_remote());
            Some(SwitcherOutcome::NewShell { workspace_id, cwd })
        }
        KeyCode::Char('a') => {
            *mode = SwitcherMode::PickAgent {
                agents: build_agent_list(!host.is_remote()),
                selected: 0,
            };
            None
        }
        KeyCode::Char('r') => {
            if let Some(row) = model.selected_row() {
                *mode = SwitcherMode::Rename {
                    input: row.display_name.clone(),
                };
            }
            None
        }
        KeyCode::Char('k') => {
            if let Some(target) = model.selected_row().map(|row| row.target.clone()) {
                let res = match &target {
                    SessionTarget::Terminal(id) => host.call(Op::KillTerminal { id: id.clone() }),
                    SessionTarget::Chat { thread_id, .. } => host.call(Op::ArchiveChat {
                        thread_id: *thread_id,
                    }),
                };
                match res {
                    Ok(_) => {
                        if let Ok(fresh) = host.list_state() {
                            model.update_snapshot(fresh, detect_git);
                        }
                        *notice = Some(format!(
                            "{} {}.",
                            match target {
                                SessionTarget::Terminal(_) => "Killed shell",
                                SessionTarget::Chat { .. } => "Archived chat",
                            },
                            target.id_str()
                        ));
                    }
                    Err(err) => {
                        *notice = Some(format!("Action failed: {err}"));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn target_workspace_and_cwd(
    model: &SwitcherModel,
    is_remote: bool,
) -> (Option<String>, String) {
    if let Some(row) = model.selected_row() {
        return (row.workspace_id.clone(), row.cwd.clone());
    }
    if is_remote {
        if let Some(ws) = model
            .snapshot()
            .spaces
            .workspaces()
            .iter()
            .find(|w| !w.cwd.trim().is_empty())
        {
            return (Some(ws.id.clone()), ws.cwd.clone());
        }
        // Ask the remote daemon to start in its own default home directory
        // rather than sending the local machine's working directory.
        return (None, "~".to_owned());
    }
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_owned());
    let workspace_id = workspace_for_cwd(model.snapshot(), &cwd);
    (workspace_id, cwd)
}

fn build_agent_list(check_local_installed: bool) -> Vec<(Agent, bool)> {
    let installed: HashSet<Agent> = if check_local_installed {
        let path = crate::agents::search_path(
            std::env::var_os("PATH").as_deref(),
            std::env::home_dir().as_deref(),
        );
        crate::agents::installed(Some(&path)).into_iter().collect()
    } else {
        Agent::ALL.iter().copied().collect()
    };

    let mut list: Vec<(Agent, bool)> = Agent::ALL
        .iter()
        .copied()
        .map(|agent| (agent, installed.contains(&agent)))
        .collect();
    list.sort_by_key(|(agent, is_installed)| (!*is_installed, agent.name()));
    list
}

fn fetch_preview(host: &mut HostClient, model: &SwitcherModel) -> (String, Vec<String>) {
    let Some(row) = model.selected_row() else {
        return ("Preview".to_owned(), Vec::new());
    };
    let title = format!("{} · {}", row.display_name, row.badge_text);
    match &row.target {
        SessionTarget::Terminal(id) => {
            let (cols, rows) = model
                .snapshot()
                .terminals
                .iter()
                .find(|t| &t.id == id)
                .map(|t| (t.cols, t.rows))
                .unwrap_or((100, 40));
            let bytes = match host.call(Op::CaptureTerminal {
                id: id.clone(),
                max_bytes: Some(PREVIEW_MAX_BYTES),
            }) {
                Ok(ReplyBody::Capture { bytes }) => bytes,
                _ => Vec::new(),
            };
            let mut lines = vec![
                format!("Shell: {}", id.as_str()),
                format!("CWD:   {}", sanitize_display_text(&row.cwd)),
                "────────────────────────".to_owned(),
            ];
            lines.extend(render_terminal_lines(
                &bytes,
                cols,
                rows,
                Some(PREVIEW_MAX_LINES),
            ));
            (title, lines)
        }
        SessionTarget::Chat {
            thread_id,
            endpoint_id,
        } => {
            let Some(chat) = model
                .snapshot()
                .chats
                .iter()
                .find(|c| &c.thread_id == thread_id)
            else {
                return (title, Vec::new());
            };
            let recent = read_chat_preview_lines(host, thread_id, endpoint_id, 30);
            (title, format_chat_preview(chat, &recent))
        }
    }
}
