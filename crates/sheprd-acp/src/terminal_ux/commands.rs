//! Scriptable CLI subcommands against `sheprd-acp daemon`:
//! `ls`, `new`, `capture`, `send`, `wait`, `kill`, and `pin`.

use std::{
    io::{BufReader, BufWriter, IsTerminal},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::json;
use sheprd_chat_protocol::{
    ClientKind, ClientMessage, Command as ChatCommand, CommandId, EntryKind,
    REVISION as CHAT_REVISION, ServerMessage, VERSION as CHAT_VERSION, read_frame as read_chat,
    thread as chat_thread, write_frame as write_chat,
};
use sheprd_daemon::protocol::{
    BootPolicy, EventKind, Op, ReplyBody, RunState, StateSnapshot, ThreadId,
};

use super::{
    CaptureOptions, KillOptions, NewOptions, NewTarget, PinOptions, SendOptions, WaitCondition,
    WaitOptions,
    switcher::model::{
        SessionTarget, SwitcherModel, badge_for_chat, badge_for_terminal, render_terminal_lines,
        resolve_target, sanitize_display_text, terminal_display_name, workspace_for_cwd,
    },
    transport::{HostClient, NextEvent},
};

const DEFAULT_CAPTURE_MAX_BYTES: usize = 256 * 1024;
const WAIT_POLL_SLICE: Duration = Duration::from_millis(100);

/// Runs `sheprd-acp ls [--json]`.
pub(crate) fn run_ls(host: &mut HostClient, json_output: bool) -> Result<()> {
    let snapshot = host.list_state()?;
    if json_output {
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
        return Ok(());
    }

    let model = SwitcherModel::new(snapshot, !host.is_remote());
    if model.items().is_empty() {
        println!("No active workspaces, shells, or chats.");
        return Ok(());
    }

    for entry in model.display_entries() {
        match entry {
            super::switcher::model::DisplayEntry::WorkspaceHeader {
                label,
                branch,
                count,
            } => {
                if let Some(branch) = branch {
                    println!("\n{label} ({branch}) [{count}]");
                } else {
                    println!("\n{label} [{count}]");
                }
            }
            super::switcher::model::DisplayEntry::Session(match_idx) => {
                let item_idx = model.matched_indices()[*match_idx];
                let row = &model.items()[item_idx];
                println!(
                    "  {:11}  {:14}  {:24}  {}",
                    row.badge_text,
                    short_display_id(&row.target.id_str()),
                    row.display_name,
                    row.subtitle
                );
            }
        }
    }
    Ok(())
}

/// Runs `sheprd-acp new [sh | AGENT] ...`, returning the created target if the
/// caller should immediately attach interactively.
pub(crate) fn run_new(
    host: &mut HostClient,
    options: &NewOptions,
) -> Result<Option<SessionTarget>> {
    let snapshot = host.list_state()?;
    let cwd = resolve_cli_cwd(options.cwd.as_deref(), host.is_remote())?;
    let workspace_id = workspace_for_cwd(&snapshot, &cwd);
    let (cols, rows) = crossterm::terminal::size().unwrap_or((120, 40));

    let (target, json_value, human_line) = match options.target {
        NewTarget::Shell => {
            let reply = host.call(Op::SpawnTerminal {
                workspace_id,
                cwd,
                argv: options.argv.clone(),
                env: Vec::new(),
                cols: cols.max(20),
                rows: rows.max(5),
                boot_policy: BootPolicy::Shell,
                label: options.label.clone(),
                labels: std::collections::BTreeMap::new(),
            })?;
            let ReplyBody::Terminal(record) = reply else {
                bail!("unexpected reply to SpawnTerminal: {reply:?}");
            };
            let target = SessionTarget::Terminal(record.id.clone());
            let line = format!(
                "Created shell {} ({})",
                record.id.as_str(),
                terminal_display_name(&record)
            );
            let value = serde_json::to_value(&*record)?;
            (target, value, line)
        }
        NewTarget::Chat(agent) => {
            let reply = host.call(Op::CreateChat {
                workspace_id,
                cwd,
                agent,
                model: None,
                mode: None,
                auto_accept: false,
                prompt: None,
                title: options.label.clone(),
                resume_session_id: None,
                continue_from: None,
                find_file: None,
            })?;
            let ReplyBody::Chat(record) = reply else {
                bail!("unexpected reply to CreateChat: {reply:?}");
            };
            let target = SessionTarget::Chat {
                thread_id: record.thread_id,
                endpoint_id: record.endpoint_id.clone(),
            };
            let line = format!("Created {} chat {}", record.agent.name(), record.thread_id);
            let value = serde_json::to_value(&*record)?;
            (target, value, line)
        }
    };

    if options.json {
        println!("{}", serde_json::to_string_pretty(&json_value)?);
        return Ok(None);
    }

    let should_attach =
        !options.no_attach && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if should_attach {
        return Ok(Some(target));
    }

    println!("{human_line}");
    Ok(None)
}

/// Runs `sheprd-acp capture <id> [--lines N] [--max-bytes N] [--json]`.
pub(crate) fn run_capture(host: &mut HostClient, options: &CaptureOptions) -> Result<()> {
    let snapshot = host.list_state()?;
    let target = resolve_target(&snapshot, &options.target, false)
        .ok_or_else(|| anyhow!("no session matching `{}`", options.target))?;

    match target {
        SessionTarget::Terminal(id) => {
            let max_bytes = options.max_bytes.unwrap_or(DEFAULT_CAPTURE_MAX_BYTES);
            let (cols, rows) = snapshot
                .terminals
                .iter()
                .find(|t| t.id == id)
                .map(|t| (t.cols, t.rows))
                .unwrap_or((120, 40));
            let reply = host.call(Op::CaptureTerminal {
                id: id.clone(),
                max_bytes: Some(max_bytes),
            })?;
            let ReplyBody::Capture { bytes } = reply else {
                bail!("unexpected reply to CaptureTerminal: {reply:?}");
            };
            let lines = render_terminal_lines(&bytes, cols, rows, options.lines);
            let text = lines.join("\n");
            if options.json {
                let value = json!({
                    "id": id.as_str(),
                    "kind": "terminal",
                    "byte_len": bytes.len(),
                    "lines": lines,
                    "text": text,
                });
                println!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                let safe_text = sanitize_capture_lines(&lines);
                if !safe_text.is_empty() {
                    println!("{safe_text}");
                }
            }
            Ok(())
        }
        SessionTarget::Chat {
            thread_id,
            endpoint_id,
        } => {
            let max_lines = options.lines.unwrap_or(50);
            let lines = read_chat_preview_lines(host, &thread_id, &endpoint_id, max_lines);
            let text = lines.join("\n");
            if options.json {
                let value = json!({
                    "id": thread_id.to_string(),
                    "endpoint_id": endpoint_id.as_str(),
                    "kind": "chat",
                    "lines": lines,
                    "text": text,
                });
                println!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                let safe_text = sanitize_capture_lines(&lines);
                if !safe_text.is_empty() {
                    println!("{safe_text}");
                }
            }
            Ok(())
        }
    }
}

/// Runs `sheprd-acp send <id> <text>`.
pub(crate) fn run_send(host: &mut HostClient, options: &SendOptions) -> Result<()> {
    let snapshot = host.list_state()?;
    let target = resolve_target(&snapshot, &options.target, false)
        .ok_or_else(|| anyhow!("no session matching `{}`", options.target))?;

    match target {
        SessionTarget::Terminal(id) => {
            let mut bytes = options.text.as_bytes().to_vec();
            if !options.no_newline && !bytes.ends_with(b"\n") && !bytes.ends_with(b"\r") {
                bytes.push(b'\n');
            }
            let sent_len = bytes.len();
            host.call(Op::SendTerminalInput {
                id: id.clone(),
                bytes,
            })?;
            if options.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "id": id.as_str(),
                        "kind": "terminal",
                        "bytes_sent": sent_len,
                    }))?
                );
            }
            Ok(())
        }
        SessionTarget::Chat {
            thread_id,
            endpoint_id,
        } => {
            // Ensure the chat worker is awake before connecting to its endpoint.
            let _ = host.call(Op::WakeChat { thread_id })?;
            send_chat_prompt(host, &endpoint_id, options.text.clone())?;
            if options.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "id": thread_id.to_string(),
                        "endpoint_id": endpoint_id.as_str(),
                        "kind": "chat",
                    }))?
                );
            }
            Ok(())
        }
    }
}

/// Runs `sheprd-acp wait <id> --until idle|blocked|exit [--timeout SECS] [--json]`.
pub(crate) fn run_wait(host: &mut HostClient, options: &WaitOptions) -> Result<()> {
    let snapshot = host.list_state()?;
    let target = resolve_target(&snapshot, &options.target, false)
        .ok_or_else(|| anyhow!("no session matching `{}`", options.target))?;
    validate_wait_condition(&target, options.until)?;

    let deadline = options
        .timeout_secs
        .map(|secs| Instant::now() + Duration::from_secs(secs));

    if let Some(state) = current_state_for_target(&snapshot, &target)
        && condition_matches(options.until, state)
    {
        return print_wait_result(&target, options.until, state, options.json);
    }

    loop {
        if let Some(limit) = deadline
            && Instant::now() >= limit
        {
            bail!(
                "timed out waiting for `{}` to reach `{}`",
                target.id_str(),
                options.until.as_str()
            );
        }
        let slice = match deadline {
            Some(limit) => limit
                .saturating_duration_since(Instant::now())
                .min(WAIT_POLL_SLICE),
            None => WAIT_POLL_SLICE,
        };
        let event = match host.next_event(slice)? {
            NextEvent::Timeout => continue,
            NextEvent::Reconnected => {
                // Re-fetch full state after reconnect so transitions missed
                // during disconnect or daemon restart are never lost.
                let fresh = host.list_state()?;
                match current_state_for_target(&fresh, &target) {
                    Some(state) if condition_matches(options.until, state) => {
                        return print_wait_result(&target, options.until, state, options.json);
                    }
                    Some(_) => continue,
                    None if options.until == WaitCondition::Exit => {
                        return print_wait_result(
                            &target,
                            options.until,
                            RunState::Exited,
                            options.json,
                        );
                    }
                    None => {
                        bail!(
                            "{} `{}` was removed before reaching `{}`",
                            target.kind_str(),
                            target.id_str(),
                            options.until.as_str()
                        );
                    }
                }
            }
            NextEvent::Event(event) => event,
        };
        match (&target, event.kind) {
            (SessionTarget::Terminal(id), EventKind::TerminalUpserted(record))
                if &record.id == id =>
            {
                if condition_matches(options.until, record.run_state) {
                    return print_wait_result(
                        &target,
                        options.until,
                        record.run_state,
                        options.json,
                    );
                }
            }
            (SessionTarget::Terminal(id), EventKind::TerminalRemoved { id: removed })
                if &removed == id =>
            {
                if options.until == WaitCondition::Exit {
                    return print_wait_result(
                        &target,
                        options.until,
                        RunState::Exited,
                        options.json,
                    );
                }
                bail!(
                    "terminal `{}` was removed before reaching `{}`",
                    id.as_str(),
                    options.until.as_str()
                );
            }
            (SessionTarget::Chat { thread_id, .. }, EventKind::ChatUpserted(record))
                if &record.thread_id == thread_id =>
            {
                if condition_matches(options.until, record.run_state) {
                    return print_wait_result(
                        &target,
                        options.until,
                        record.run_state,
                        options.json,
                    );
                }
            }
            (
                SessionTarget::Chat { thread_id, .. },
                EventKind::ChatRemoved { thread_id: removed },
            ) if &removed == thread_id => {
                if options.until == WaitCondition::Exit {
                    return print_wait_result(
                        &target,
                        options.until,
                        RunState::Exited,
                        options.json,
                    );
                }
                bail!(
                    "chat `{thread_id}` was removed before reaching `{}`",
                    options.until.as_str()
                );
            }
            _ => {}
        }
    }
}

/// Runs `sheprd-acp kill <id> [--delete] [--json]`.
pub(crate) fn run_kill(host: &mut HostClient, options: &KillOptions) -> Result<()> {
    let snapshot = host.list_state()?;
    let target = resolve_target(&snapshot, &options.target, false)
        .ok_or_else(|| anyhow!("no session matching `{}`", options.target))?;

    let action = match &target {
        SessionTarget::Terminal(id) => {
            host.call(Op::KillTerminal { id: id.clone() })?;
            "killed"
        }
        SessionTarget::Chat { thread_id, .. } => {
            if options.delete {
                host.call(Op::DeleteChat {
                    thread_id: *thread_id,
                })?;
                "deleted"
            } else {
                host.call(Op::ArchiveChat {
                    thread_id: *thread_id,
                })?;
                "archived"
            }
        }
    };

    if options.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "id": target.id_str(),
                "kind": target.kind_str(),
                "action": action,
            }))?
        );
    } else {
        println!("{} {} {}", action, target.kind_str(), target.id_str());
    }
    Ok(())
}

/// Runs `sheprd-acp pin <id> --policy auto|confirm|shell [--json]`.
pub(crate) fn run_pin(host: &mut HostClient, options: &PinOptions) -> Result<()> {
    let snapshot = host.list_state()?;
    let target = resolve_target(&snapshot, &options.target, false)
        .ok_or_else(|| anyhow!("no session matching `{}`", options.target))?;

    let SessionTarget::Terminal(id) = target else {
        bail!("`pin` only applies to terminals (not chats)");
    };

    let reply = host.call(Op::UpdateTerminalMeta {
        id: id.clone(),
        boot_policy: Some(options.policy),
        label: None,
    })?;
    let ReplyBody::Terminal(record) = reply else {
        bail!("unexpected reply to UpdateTerminalMeta: {reply:?}");
    };

    if options.json {
        println!("{}", serde_json::to_string_pretty(&*record)?);
    } else {
        println!(
            "Pinned terminal {} with boot policy `{}`",
            record.id.as_str(),
            record.boot_policy
        );
    }
    Ok(())
}

/// Strips terminal escape sequences (including OSC 52 clipboard writes and
/// CSI/control characters) from captured lines before writing plain text to
/// stdout.
pub(crate) fn sanitize_capture_lines(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| sanitize_display_text(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads recent plain-text transcript lines for a chat from its local thread
/// journal (fast path) or via a brief snapshot over `open_chat_stream`.
pub(crate) fn read_chat_preview_lines(
    host: &mut HostClient,
    thread_id: &ThreadId,
    endpoint_id: &sheprd_daemon::protocol::EndpointId,
    max_lines: usize,
) -> Vec<String> {
    if !host.is_remote()
        && let Some(dir) = chat_thread::threads_dir()
    {
        let path = chat_thread::transcript_path(&dir, thread_id);
        if let Ok(contents) = chat_thread::file::Contents::read(&path) {
            return entries_to_preview_lines(&contents.entries, max_lines);
        }
    }

    let Ok(pair) = host.open_chat_stream(endpoint_id) else {
        return Vec::new();
    };
    let (reader, writer, _close_guard) = pair.into_parts();
    let mut writer = BufWriter::new(writer);
    let mut reader = BufReader::new(reader);
    let hello = ClientMessage::Hello {
        client: ClientKind::Cli,
        revision: CHAT_REVISION,
        since: None,
        version: CHAT_VERSION,
        drafts: false,
        auth: false,
        viewed: false,
        initial_tail: u32::try_from(max_lines.min(64)).unwrap_or(64),
        lazy_media: true,
    };
    if write_chat(&mut writer, &hello).is_err() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for _ in 0..4 {
        match read_chat::<_, ServerMessage>(&mut reader) {
            Ok(Some(ServerMessage::Snapshot { transcript, .. })) => {
                lines = entries_to_preview_lines(&transcript.entries, max_lines);
                break;
            }
            Ok(Some(ServerMessage::Welcome { .. })) => continue,
            _ => break,
        }
    }
    lines
}

fn send_chat_prompt(
    host: &mut HostClient,
    endpoint_id: &sheprd_daemon::protocol::EndpointId,
    text: String,
) -> Result<()> {
    let pair = host.open_chat_stream(endpoint_id)?;
    let (reader, writer, _close_guard) = pair.into_parts();
    let mut writer = BufWriter::new(writer);
    let mut reader = BufReader::new(reader);
    let hello = ClientMessage::Hello {
        client: ClientKind::Cli,
        revision: CHAT_REVISION,
        since: None,
        version: CHAT_VERSION,
        drafts: false,
        auth: false,
        viewed: false,
        initial_tail: 8,
        lazy_media: true,
    };
    write_chat(&mut writer, &hello).context("failed to send chat Hello")?;

    match read_chat::<_, ServerMessage>(&mut reader).context("failed to read chat Welcome")? {
        Some(ServerMessage::Welcome { .. }) => {}
        Some(ServerMessage::Bye { reason }) => {
            bail!("chat worker closed during handshake: {reason:?}")
        }
        _ => bail!("chat worker closed before Welcome"),
    }

    let command_id = CommandId::random();
    let frame = ClientMessage::Command {
        command: ChatCommand::Prompt {
            text,
            attachments: Vec::new(),
            origin: None,
        },
        id: command_id,
    };
    write_chat(&mut writer, &frame).context("failed to send chat Prompt")?;

    for _ in 0..32 {
        match read_chat::<_, ServerMessage>(&mut reader)? {
            Some(ServerMessage::Ack { id, rejected }) if id == command_id => match rejected {
                None => return Ok(()),
                Some(rejection) => bail!("chat rejected prompt: {rejection:?}"),
            },
            Some(ServerMessage::Bye { reason }) => {
                bail!("chat closed before acknowledging prompt: {reason:?}")
            }
            Some(_) => continue,
            None => bail!("chat disconnected before acknowledging prompt"),
        }
    }
    Ok(())
}

pub(crate) fn entries_to_preview_lines(
    entries: &[sheprd_chat_protocol::Entry],
    max_lines: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    for entry in entries {
        match &entry.kind {
            EntryKind::User { text, .. } => {
                for (i, line) in text.lines().enumerate() {
                    if i == 0 {
                        out.push(format!("> {line}"));
                    } else {
                        out.push(format!("  {line}"));
                    }
                }
            }
            EntryKind::Agent { text } => {
                for line in text.lines() {
                    out.push(line.to_owned());
                }
            }
            EntryKind::Tool(tool) => {
                out.push(format!("[tool] {} ({:?})", tool.title, tool.status));
            }
            EntryKind::Notice { text, .. } => {
                out.push(format!("[notice] {text}"));
            }
            _ => {}
        }
    }
    if out.len() > max_lines {
        let start = out.len() - max_lines;
        out.drain(..start);
    }
    out
}

pub(crate) fn validate_wait_condition(
    target: &SessionTarget,
    condition: WaitCondition,
) -> Result<()> {
    if matches!(target, SessionTarget::Terminal(_)) && condition != WaitCondition::Exit {
        bail!(
            "`wait --until {}` is only supported for chats; terminals only support `--until exit`",
            condition.as_str()
        );
    }
    Ok(())
}

pub(crate) fn condition_matches(condition: WaitCondition, state: RunState) -> bool {
    match condition {
        WaitCondition::Idle => state == RunState::Idle,
        WaitCondition::Blocked => state == RunState::Blocked,
        WaitCondition::Exit => {
            matches!(state, RunState::Exited | RunState::Crashed | RunState::Lost)
        }
    }
}

fn current_state_for_target(snapshot: &StateSnapshot, target: &SessionTarget) -> Option<RunState> {
    match target {
        SessionTarget::Terminal(id) => snapshot
            .terminals
            .iter()
            .find(|t| &t.id == id && !t.closed)
            .map(|t| t.run_state),
        SessionTarget::Chat { thread_id, .. } => snapshot
            .chats
            .iter()
            .find(|c| &c.thread_id == thread_id && !c.archived)
            .map(|c| c.run_state),
    }
}

fn print_wait_result(
    target: &SessionTarget,
    condition: WaitCondition,
    state: RunState,
    json_output: bool,
) -> Result<()> {
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "id": target.id_str(),
                "kind": target.kind_str(),
                "until": condition.as_str(),
                "run_state": state.as_str(),
            }))?
        );
    } else {
        let badge = match target {
            SessionTarget::Terminal(_) => badge_for_terminal(state).0,
            SessionTarget::Chat { .. } => badge_for_chat(state).0,
        };
        println!(
            "{} {} -> {} ({})",
            target.kind_str(),
            target.id_str(),
            state,
            badge
        );
    }
    Ok(())
}

/// Resolves `--cwd` for `sheprd-acp new`: relative local paths are resolved
/// against the CLI caller's working directory rather than the daemon's.
pub(crate) fn resolve_cli_cwd(cwd: Option<&Path>, is_remote: bool) -> Result<String> {
    if is_remote {
        return Ok(cwd
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_else(|| "~".to_owned()));
    }
    let current =
        std::env::current_dir().context("could not determine current working directory")?;
    Ok(resolve_path_against(&current, cwd)
        .to_string_lossy()
        .into_owned())
}

pub(crate) fn resolve_path_against(base: &Path, cwd: Option<&Path>) -> PathBuf {
    let Some(dir) = cwd else {
        return base.to_path_buf();
    };
    let combined = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        base.join(dir)
    };
    // Canonicalize when the path already exists so `.` and `..` collapse cleanly.
    std::fs::canonicalize(&combined).unwrap_or(combined)
}

fn short_display_id(id: &str) -> String {
    if id.chars().count() > 14 {
        let prefix: String = id.chars().take(13).collect();
        format!("{prefix}…")
    } else {
        id.to_owned()
    }
}
