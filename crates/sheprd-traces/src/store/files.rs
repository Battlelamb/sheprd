//! Worktree file-edit attribution: which recent sessions in a checkout edited
//! which files, extracted from indexed `tool_call` events.
use super::{COLUMNS, MAX_LIMIT, Store, session};
use crate::{Result, Session};
use rusqlite::{params, params_from_iter};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// Active-session recency window, matching `overlap.rs` (15 minutes).
const ACTIVE_WINDOW_MS: i64 = 15 * 60_000;
/// Most recent tool/result events inspected per session so attribution stays bounded.
const MAX_EVENTS_PER_SESSION: i64 = 1000;
/// Most sessions scanned in one worktree attribution query.
const MAX_WORKTREE_SESSIONS: usize = 64;

/// Parameters for [`Store::file_activity`].
#[derive(Clone, Debug)]
pub struct FileActivityQuery<'a> {
    /// Restrict to one host id when known; `None` searches every host.
    pub host_id: Option<&'a str>,
    /// Checkout or worktree directory to inspect (matches exact or child `cwd`).
    pub root: &'a str,
    /// Caller's home directory, used to resolve `~`-redacted paths back to
    /// checkout-relative paths without weakening redaction in the index.
    pub home: Option<&'a str>,
    /// Optional paths (relative to `root` or absolute) to filter touched files by.
    pub paths: &'a [String],
    /// Unix milliseconds lower bound on session activity (`updated_at` / `started_at`).
    pub since: i64,
    /// Current Unix milliseconds, used to mark recently active sessions.
    pub now: i64,
    /// Maximum sessions returned.
    pub limit: usize,
}

/// Aggregated mutating tool calls for one file within one session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FileTouch {
    /// Checkout-relative path when inside `root`, else normalized absolute path.
    pub path: String,
    /// Most recent mutating tool that touched `path`.
    pub tool: String,
    /// Number of non-failed mutating tool calls in the session that touched `path`.
    pub edits: usize,
    /// Unix milliseconds of the most recent edit, when timestamped.
    pub last_at: Option<i64>,
}

/// One recent session in a worktree and the files it edited.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SessionFileActivity {
    pub session: Session,
    /// Whether the session had activity within the last 15 minutes of `now`.
    pub active: bool,
    /// Touched files, newest first.
    pub files: Vec<FileTouch>,
}

impl Store {
    /// Recent sessions under `query.root` and the files each edited.
    ///
    /// When `query.paths` is empty, returns every recent session in the worktree
    /// (newest first) along with any files it edited. When `query.paths` is
    /// non-empty, returns only sessions that touched at least one matching path
    /// (supporting exact file matches and directory prefixes) and filters each
    /// session's `files` to those matches.
    pub fn file_activity(&self, query: &FileActivityQuery<'_>) -> Result<Vec<SessionFileActivity>> {
        let root = normalize_dir(query.root);
        if root.is_empty() {
            return Ok(Vec::new());
        }
        let home = query
            .home
            .map(normalize_dir)
            .filter(|dir| !dir.is_empty() && dir != "/");
        let filters: Vec<String> = query
            .paths
            .iter()
            .filter_map(|raw| normalize_target(raw, &root, &root, home.as_deref()))
            .collect();
        let limit = query.limit.clamp(1, MAX_WORKTREE_SESSIONS);
        let scan_limit = if filters.is_empty() {
            limit
        } else {
            MAX_WORKTREE_SESSIONS
        };
        let sessions = self.recent_sessions_under(query.host_id, &root, query.since, scan_limit)?;
        let mut results = Vec::new();
        for session in sessions {
            let base = session
                .cwd
                .as_deref()
                .map(normalize_dir)
                .filter(|dir| !dir.is_empty())
                .unwrap_or_else(|| root.clone());
            let mut touches =
                self.session_file_touches(&session.id, &base, &root, home.as_deref())?;
            if !filters.is_empty() {
                touches.retain(|touch| {
                    filters
                        .iter()
                        .any(|filter| path_matches(&touch.path, filter))
                });
                if touches.is_empty() {
                    continue;
                }
            }
            let active = session
                .updated_at
                .or(session.started_at)
                .is_some_and(|at| query.now.saturating_sub(at) <= ACTIVE_WINDOW_MS);
            results.push(SessionFileActivity {
                session,
                active,
                files: touches,
            });
            if results.len() >= limit {
                break;
            }
        }
        Ok(results)
    }

    fn recent_sessions_under(
        &self,
        host_id: Option<&str>,
        root: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<Session>> {
        const CWD: &str = "replace(s.cwd, char(92), '/')";
        let mut sql = format!(
            "SELECT {COLUMNS} FROM sessions s JOIN hosts h USING (host_id)
             WHERE ({CWD} = ?1 OR substr({CWD}, 1, length(?1) + 1) = ?1 || '/')
               AND coalesce(s.updated_at, s.started_at, 0) >= ?2"
        );
        let mut values: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Text(root.to_owned()),
            rusqlite::types::Value::Integer(since),
        ];
        if let Some(host_id) = host_id {
            sql.push_str(" AND s.host_id = ?3");
            values.push(rusqlite::types::Value::Text(host_id.to_owned()));
        }
        sql.push_str(&format!(
            " ORDER BY coalesce(s.updated_at, s.started_at, 0) DESC LIMIT {}",
            limit.min(MAX_LIMIT)
        ));
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(values), session)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.extend(row?);
        }
        Ok(sessions)
    }

    fn session_file_touches(
        &self,
        session_id: &str,
        session_cwd: &str,
        root: &str,
        home: Option<&str>,
    ) -> Result<Vec<FileTouch>> {
        // Read the most recent tool calls and their outcomes in chronological
        // order so failed tool calls (`error`) are excluded rather than
        // credited as successful file edits.
        let mut statement = self.connection.prepare_cached(
            "SELECT kind, at, tool, text FROM (
                 SELECT seq, kind, at, tool, text FROM events
                 WHERE session_id = ?1
                   AND kind IN ('tool_call', 'tool_result', 'error', 'user')
                 ORDER BY seq DESC LIMIT ?2
             ) ORDER BY seq ASC",
        )?;
        let rows = statement.query_map(params![session_id, MAX_EVENTS_PER_SESSION], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;

        struct PendingCall {
            at: Option<i64>,
            tool: String,
            paths: Vec<String>,
        }

        let mut by_path: BTreeMap<String, FileTouch> = BTreeMap::new();
        let mut pending: VecDeque<PendingCall> = VecDeque::new();
        let record_call = |by_path: &mut BTreeMap<String, FileTouch>, call: PendingCall| {
            for raw in call.paths {
                let Some(path) = normalize_target(&raw, session_cwd, root, home) else {
                    continue;
                };
                match by_path.get_mut(&path) {
                    Some(entry) => {
                        entry.edits += 1;
                        if call.at > entry.last_at {
                            entry.last_at = call.at;
                            entry.tool = call.tool.clone();
                        }
                    }
                    None => {
                        by_path.insert(
                            path.clone(),
                            FileTouch {
                                path,
                                tool: call.tool.clone(),
                                edits: 1,
                                last_at: call.at,
                            },
                        );
                    }
                }
            }
        };

        for row in rows {
            let (kind, at, tool, text) = row?;
            match kind.as_str() {
                "tool_call" => {
                    let tool_name = tool.unwrap_or_default();
                    let paths = extract_edited_paths(&tool_name, &text);
                    pending.push_back(PendingCall {
                        at,
                        tool: tool_name,
                        paths,
                    });
                }
                "tool_result" => {
                    if let Some(call) = pending.pop_front() {
                        record_call(&mut by_path, call);
                    }
                }
                "error" => {
                    // Drop the corresponding pending tool call so failed edits
                    // are not reported as changes to the file.
                    let _ = pending.pop_front();
                }
                "user" => {
                    while let Some(call) = pending.pop_front() {
                        record_call(&mut by_path, call);
                    }
                }
                _ => {}
            }
        }
        // Keep in-flight tool calls whose result has not been logged yet.
        while let Some(call) = pending.pop_front() {
            record_call(&mut by_path, call);
        }

        let mut touches: Vec<FileTouch> = by_path.into_values().collect();
        touches.sort_by(|a, b| b.last_at.cmp(&a.last_at).then_with(|| a.path.cmp(&b.path)));
        Ok(touches)
    }
}

/// Extracts file paths edited by a known mutating tool call from its redacted
/// argument payload (handling both valid JSON and payloads truncated at
/// `MAX_TEXT`).
pub(crate) fn extract_edited_paths(tool: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = tool.to_ascii_lowercase();
    match lower.as_str() {
        "edit"
        | "write"
        | "edit_file"
        | "write_file"
        | "create_file"
        | "delete_file"
        | "write_to_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "multiedit"
        | "multi_edit"
        | "notebookedit"
        | "notebook_edit" => {
            if let Ok(value) = serde_json::from_str::<Value>(text) {
                extract_json_paths(&value, &mut out);
            } else {
                extract_truncated_json_paths(text, &mut out);
            }
        }
        "apply_patch" => {
            if let Ok(value) = serde_json::from_str::<Value>(text) {
                let patch = value
                    .as_str()
                    .or_else(|| value.get("patch").and_then(Value::as_str))
                    .or_else(|| value.get("input").and_then(Value::as_str))
                    .unwrap_or(text);
                extract_apply_patch_paths(patch, &mut out);
            } else {
                extract_apply_patch_paths(text, &mut out);
            }
        }
        _ => {}
    }
    out
}

fn push_unique(out: &mut Vec<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return;
    }
    if !out.iter().any(|existing| existing == trimmed) {
        out.push(trimmed.to_owned());
    }
}

fn extract_json_paths(value: &Value, out: &mut Vec<String>) {
    for key in ["file_path", "notebook_path", "TargetFile", "path"] {
        if let Some(p) = value.get(key).and_then(Value::as_str) {
            push_unique(out, p);
        }
    }
    if let Some(edits) = value.get("edits").and_then(Value::as_array) {
        for edit in edits {
            for key in ["file_path", "path"] {
                if let Some(p) = edit.get(key).and_then(Value::as_str) {
                    push_unique(out, p);
                }
            }
        }
    }
}

/// Fallback extractor for JSON tool payloads truncated at `MAX_TEXT` (e.g. a
/// `Write` call whose file `content` exceeded 4 KiB).
fn extract_truncated_json_paths(text: &str, out: &mut Vec<String>) {
    for key in ["file_path", "notebook_path", "TargetFile", "path"] {
        let needle = format!("\"{key}\"");
        let mut cursor = 0;
        while let Some(pos) = text[cursor..].find(&needle) {
            let after_key = cursor + pos + needle.len();
            let rest = text[after_key..].trim_start();
            if let Some(after_colon) = rest.strip_prefix(':') {
                let val = after_colon.trim_start();
                if let Some((decoded, consumed)) = parse_json_string_prefix(val) {
                    push_unique(out, &decoded);
                    cursor = after_key + consumed;
                    continue;
                }
            }
            cursor = after_key;
        }
    }
}

fn parse_json_string_prefix(text: &str) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    if bytes.first().copied() != Some(b'"') {
        return None;
    }
    let mut index = 1;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            let token = &text[..=index];
            let decoded: String = serde_json::from_str(token).ok()?;
            return Some((decoded, index + 1));
        }
        index += 1;
    }
    None
}

fn extract_apply_patch_paths(patch: &str, out: &mut Vec<String>) {
    // Handle both raw patches (`\n`) and truncated JSON-encoded patches (`\\n`).
    let normalized = if patch.trim_start().starts_with('{') && patch.contains("\\n") {
        patch.replace("\\n", "\n")
    } else {
        patch.to_owned()
    };
    for line in normalized.lines() {
        let trimmed = line.trim_start_matches(['"', '{', ' ']);
        for prefix in [
            "*** Update File: ",
            "*** Add File: ",
            "*** Delete File: ",
            "*** Move to: ",
        ] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let cleaned = rest.trim_end_matches(['"', '}', ',', '\r']);
                push_unique(out, cleaned);
            }
        }
    }
}

fn normalize_dir(raw: &str) -> String {
    let cleaned = normalize_lexical(&raw.replace('\\', "/"));
    if cleaned == "/" {
        cleaned
    } else {
        cleaned.trim_end_matches('/').to_owned()
    }
}

fn normalize_target(
    raw: &str,
    session_cwd: &str,
    root: &str,
    home: Option<&str>,
) -> Option<String> {
    let replaced = raw.trim().replace('\\', "/");
    if replaced.is_empty() {
        return None;
    }
    let combined = if replaced == "~" {
        match home {
            Some(home) => home.to_owned(),
            None => return Some("~".to_owned()),
        }
    } else if let Some(rest) = replaced.strip_prefix("~/") {
        match home {
            Some(home) => format!("{home}/{rest}"),
            None => return Some(format!("~/{}", normalize_lexical(rest))),
        }
    } else if is_absolute(&replaced) {
        replaced
    } else if session_cwd == "/" {
        format!("/{replaced}")
    } else {
        format!("{}/{replaced}", session_cwd.trim_end_matches('/'))
    };
    let normalized = normalize_lexical(&combined);
    if normalized == root {
        return Some(".".to_owned());
    }
    let prefix = if root == "/" {
        "/".to_owned()
    } else {
        format!("{root}/")
    };
    if let Some(rel) = normalized.strip_prefix(&prefix) {
        let rel = rel.trim_start_matches('/');
        if !rel.is_empty() {
            return Some(rel.to_owned());
        }
    }
    Some(normalized)
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
        || (path.len() >= 3
            && path.as_bytes()[0].is_ascii_alphabetic()
            && path.as_bytes()[1] == b':'
            && path.as_bytes()[2] == b'/')
}

fn normalize_lexical(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if let Some(&last) = parts.last() {
                    if last != ".." {
                        parts.pop();
                    } else if !absolute {
                        parts.push("..");
                    }
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if absolute {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

fn path_matches(touched: &str, filter: &str) -> bool {
    if filter == "." || touched == filter {
        return true;
    }
    let touched = touched.trim_end_matches('/');
    let filter = filter.trim_end_matches('/');
    touched == filter
        || touched
            .strip_prefix(filter)
            .is_some_and(|rest| rest.starts_with('/'))
        || filter
            .strip_prefix(touched)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests;
