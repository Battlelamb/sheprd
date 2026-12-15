//! `sheprd traces`: local queries over the host's indexed agent session traces
//! without starting GPUI, including per-worktree file-edit attribution.

use super::{Output, locks::bash_git::checkout_root_or_cwd};
use crate::{
    cli::control::TracesCommand,
    control::{Error as ControlError, ErrorCode},
};
use sheprd_client::herdr::AgentKind;
use sheprd_traces::{FileActivityQuery, Host, Session, SessionFileActivity, Store};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

fn rejected(code: ErrorCode, message: impl Into<String>) -> crate::Error {
    ControlError::Rejected {
        code,
        message: message.into(),
    }
    .into()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn open_read_only() -> crate::Result<Option<(Store, Option<String>)>> {
    let Some(path) = sheprd_traces::path() else {
        return Ok(None);
    };
    let host_id = path
        .parent()
        .and_then(|state| Host::local(state).ok())
        .map(|host| host.id);
    let store =
        Store::open_read_only(&path).map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?;
    Ok(store.map(|store| (store, host_id)))
}

fn parse_agent(name: Option<&str>) -> crate::Result<Option<AgentKind>> {
    match name {
        None => Ok(None),
        Some(raw) => AgentKind::parse(raw)
            .map(Some)
            .ok_or_else(|| rejected(ErrorCode::InvalidRequest, format!("Unknown agent `{raw}`"))),
    }
}

fn resolve_roots(cwd: Option<&Path>) -> crate::Result<(PathBuf, Option<PathBuf>)> {
    let base = match cwd {
        Some(dir) => dir.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let abs = std::path::absolute(&base)?;
    let raw_root = checkout_root_or_cwd(&abs);
    let canonical = std::fs::canonicalize(&raw_root).ok();
    let alt = canonical
        .as_ref()
        .filter(|canon| *canon != &raw_root)
        .cloned();
    Ok((raw_root, alt))
}

pub(super) fn run(command: TracesCommand) -> crate::Result<Output> {
    match command {
        TracesCommand::Files {
            paths,
            cwd,
            hours,
            limit,
        } => run_files(&paths, cwd.as_deref(), hours, limit),
        TracesCommand::List {
            cwd,
            all,
            agent,
            limit,
        } => run_list(cwd.as_deref(), all, agent.as_deref(), limit),
        TracesCommand::Overlap {
            days,
            agent,
            host,
            at,
        } => run_overlap(days, agent.as_deref(), host.as_deref(), at),
    }
}

fn run_files(
    paths: &[String],
    cwd: Option<&Path>,
    hours: u64,
    limit: usize,
) -> crate::Result<Output> {
    let (raw_root, alt_root) = resolve_roots(cwd)?;
    let root_text = raw_root.display().to_string();
    let Some((store, host_id)) = open_read_only()? else {
        let json = serde_json::json!({ "root": root_text, "sessions": [] });
        return Ok(Output::data("No indexed agent sessions found", &json)?.nothing());
    };
    let home_text = crate::config::home()
        .ok()
        .map(|dir| dir.display().to_string());
    let now = now_ms();
    let since = now.saturating_sub(i64::try_from(hours).unwrap_or(6) * 3_600_000);
    let mut query = FileActivityQuery {
        host_id: host_id.as_deref(),
        root: &root_text,
        home: home_text.as_deref(),
        paths,
        since,
        now,
        limit,
    };
    let mut sessions = store
        .file_activity(&query)
        .map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?;
    if sessions.is_empty()
        && let Some(canon) = alt_root.as_deref()
    {
        let canon_text = canon.display().to_string();
        query.root = &canon_text;
        sessions = store
            .file_activity(&query)
            .map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?;
    }
    let json = serde_json::json!({ "root": root_text, "sessions": sessions });
    if sessions.is_empty() {
        let msg = if paths.is_empty() {
            format!("No recent agent sessions in {root_text} (last {hours}h)")
        } else {
            format!(
                "No recent agent sessions edited {} in {root_text} (last {hours}h)",
                paths.join(", ")
            )
        };
        return Ok(Output::data(msg, &json)?.nothing());
    }
    Output::data(format_file_activity(&sessions, now), &json)
}

fn run_list(
    cwd: Option<&Path>,
    all: bool,
    agent: Option<&str>,
    limit: usize,
) -> crate::Result<Output> {
    let agent = parse_agent(agent)?;
    let Some((store, host_id)) = open_read_only()? else {
        let json = serde_json::json!({ "sessions": [] });
        return Ok(Output::data("No indexed agent sessions found", &json)?.nothing());
    };
    let mut sessions = if all {
        store
            .sessions(agent, limit)
            .map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?
    } else {
        let (raw_root, alt_root) = resolve_roots(cwd)?;
        let raw_text = raw_root.display().to_string();
        let alt_text = alt_root.as_ref().map(|p| p.display().to_string());
        let mut folders: Vec<&str> = vec![raw_text.as_str()];
        if let Some(alt) = alt_text.as_deref() {
            folders.push(alt);
        }
        match host_id.as_deref() {
            Some(host) => store
                .sessions_under_agent(host, &folders, agent, limit)
                .map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?,
            None => store
                .sessions(agent, limit)
                .map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?,
        }
    };
    sessions.truncate(limit);
    let json = serde_json::json!({ "sessions": sessions });
    if sessions.is_empty() {
        return Ok(Output::data("No matching agent sessions", &json)?.nothing());
    }
    let text = sessions
        .iter()
        .map(format_session_line)
        .collect::<Vec<_>>()
        .join("\n");
    Output::data(text, &json)
}

fn run_overlap(
    days: u32,
    agent: Option<&str>,
    host: Option<&str>,
    at: Option<i64>,
) -> crate::Result<Output> {
    let agent = parse_agent(agent)?;
    let Some((store, _)) = open_read_only()? else {
        let json = serde_json::json!({ "sessions": [] });
        return Ok(Output::data("No indexed agent sessions found", &json)?.nothing());
    };
    let host_slice = host.map(|id| [id]);
    let hosts = host_slice.as_ref().map(|ids| ids.as_slice());
    if let Some(at) = at {
        let sessions = store
            .active_sessions(at, hosts, agent)
            .map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?;
        let json = serde_json::json!({ "at": at, "sessions": sessions });
        if sessions.is_empty() {
            return Ok(Output::data("No active sessions at that time", &json)?.nothing());
        }
        let text = sessions
            .iter()
            .map(format_session_line)
            .collect::<Vec<_>>()
            .join("\n");
        Output::data(text, &json)
    } else {
        let overlap = store
            .overlap(now_ms(), days, hosts, agent)
            .map_err(|e| rejected(ErrorCode::Failed, e.to_string()))?;
        let mut text = format!("{} active in the last 15 minutes", overlap.recent.count);
        for peak in &overlap.daily {
            let _ = write!(text, "\n{}  {} peak", format_time(peak.at), peak.count);
        }
        Output::data(text, &overlap)
    }
}

fn format_age_ms(now: i64, at: Option<i64>) -> String {
    let Some(at) = at else {
        return "unknown".to_owned();
    };
    let secs = (now - at).max(0) / 1000;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h {}m ago", secs / 3600, (secs % 3600) / 60)
    }
}

fn format_file_activity(sessions: &[SessionFileActivity], now: i64) -> String {
    let mut out = String::new();
    for (index, item) in sessions.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let state = if item.active { "active" } else { "recent" };
        let title = item.session.title.as_deref().unwrap_or("(untitled)");
        let ago = format_age_ms(now, item.session.updated_at.or(item.session.started_at));
        let _ = write!(
            out,
            "{:<8} {:<6} {:<8} {:?}",
            item.session.agent.name(),
            state,
            ago,
            title
        );
        if let Some(branch) = item.session.branch.as_deref() {
            let _ = write!(out, "  [branch: {branch}]");
        }
        let _ = write!(out, "  (session: {})", item.session.native_id);
        if item.files.is_empty() {
            out.push_str("\n  (no file edits recorded)");
        } else {
            for touch in &item.files {
                let plural = if touch.edits == 1 { "edit" } else { "edits" };
                let _ = write!(
                    out,
                    "\n  {}  ({} {plural}, {}, {})",
                    touch.path,
                    touch.edits,
                    touch.tool,
                    format_age_ms(now, touch.last_at)
                );
            }
        }
    }
    out
}

fn format_session_line(session: &Session) -> String {
    format!(
        "{}  {:<8} {:<12} {:>5} msgs  {:<22} {}",
        session.updated_at.map_or_else(|| "-".into(), format_time),
        session.agent.name(),
        session.host,
        session.messages,
        session.model.as_deref().unwrap_or("-"),
        session.title.as_deref().unwrap_or("(untitled)"),
    )
}

fn format_time(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
