//! Searching indexed trace sessions across metadata and full-text events.
use super::{COLUMNS, MAX_LIMIT, Store, session};
use crate::{Result, Session};
use rusqlite::params;
use std::collections::HashSet;

/// Most FTS5 query tokens kept from a user query, bounding index work.
const MAX_FTS_TOKENS: usize = 8;

/// Parameters for [`Store::search_sessions`].
#[derive(Clone, Debug)]
pub struct SearchQuery<'a> {
    /// Free-text query matched against session metadata and `events_fts`.
    pub query: &'a str,
    /// Restrict to these host IDs; `None` searches every host, `Some(&[])`
    /// matches nothing.
    pub hosts: Option<&'a [&'a str]>,
    /// Maximum sessions returned, clamped to `1..=MAX_LIMIT`.
    pub limit: usize,
}

/// One session matched by [`Store::search_sessions`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionMatch {
    pub session: Session,
    /// Matched event text when found via `events_fts` rather than metadata.
    pub snippet: Option<String>,
}

impl Store {
    /// Searches sessions by metadata (`title`, `cwd`, `branch`, `model`, host
    /// label, `agent`) and full-text event content (`events_fts`), returning
    /// metadata matches first and then full-text matches, newest first and
    /// deduplicated by session ID.
    pub fn search_sessions(&self, query: &SearchQuery<'_>) -> Result<Vec<SessionMatch>> {
        let trimmed = query.query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        if matches!(query.hosts, Some(&[])) {
            return Ok(Vec::new());
        }
        let limit = query.limit.clamp(1, MAX_LIMIT);
        let hosts_json = query
            .hosts
            .map(serde_json::to_string)
            .transpose()
            .map_err(crate::Error::State)?;
        let mut results = Vec::new();
        let mut seen = HashSet::new();

        // Phase 1: session metadata matches (fast, exact substring).
        let like = like_pattern(trimmed);
        let mut meta = self.connection.prepare_cached(&format!(
            "SELECT {COLUMNS}
             FROM sessions s
             JOIN hosts h ON h.host_id = s.host_id
             WHERE (?2 IS NULL OR s.host_id IN (SELECT value FROM json_each(?2)))
               AND (
                   COALESCE(s.title, '') LIKE ?1 ESCAPE '\\'
                OR COALESCE(s.cwd, '') LIKE ?1 ESCAPE '\\'
                OR COALESCE(s.branch, '') LIKE ?1 ESCAPE '\\'
                OR COALESCE(s.model, '') LIKE ?1 ESCAPE '\\'
                OR h.label LIKE ?1 ESCAPE '\\'
                OR s.agent LIKE ?1 ESCAPE '\\'
               )
             ORDER BY COALESCE(s.updated_at, s.started_at, 0) DESC, s.session_id
             LIMIT ?3"
        ))?;
        let meta_rows =
            meta.query_map(params![&like, hosts_json.as_deref(), limit as i64], session)?;
        for row in meta_rows {
            if let Some(session) = row?
                && seen.insert(session.id.clone())
            {
                results.push(SessionMatch {
                    session,
                    snippet: None,
                });
            }
        }
        if results.len() >= limit {
            results.truncate(limit);
            return Ok(results);
        }

        // Phase 2: full-text search over event tools and bodies (`events_fts`).
        let Some(fts) = fts_query(trimmed) else {
            return Ok(results);
        };
        let remaining = limit - results.len();
        // Ask for enough rows to cover sessions already returned in phase 1.
        let fetch = (remaining + seen.len()).min(MAX_LIMIT) as i64;
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {COLUMNS}, e.tool, e.text, MAX(e.id)
             FROM events_fts
             JOIN events e ON e.id = events_fts.rowid
             JOIN sessions s ON s.session_id = e.session_id
             JOIN hosts h ON h.host_id = s.host_id
             WHERE events_fts MATCH ?1
               AND (?2 IS NULL OR s.host_id IN (SELECT value FROM json_each(?2)))
             GROUP BY s.session_id
             ORDER BY COALESCE(s.updated_at, s.started_at, 0) DESC, s.session_id
             LIMIT ?3"
        ))?;
        let fts_rows = statement.query_map(params![&fts, hosts_json.as_deref(), fetch], |row| {
            let parsed = session(row)?;
            let tool: Option<String> = row.get(20)?;
            let text: String = row.get(21)?;
            Ok((parsed, tool, text))
        })?;
        for row in fts_rows {
            let (Some(session), tool, text) = row? else {
                continue;
            };
            if seen.insert(session.id.clone()) {
                results.push(SessionMatch {
                    session,
                    snippet: format_snippet(tool.as_deref(), &text, trimmed),
                });
                if results.len() >= limit {
                    break;
                }
            }
        }
        Ok(results)
    }
}

/// Escapes `%`, `_`, and `\` for a SQL `LIKE ... ESCAPE '\'` substring match.
fn like_pattern(query: &str) -> String {
    let mut out = String::with_capacity(query.len() + 2);
    out.push('%');
    for ch in query.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

/// Converts arbitrary user text into a safe FTS5 `MATCH` expression.
/// Each whitespace-separated token with at least one alphanumeric character is
/// quoted as a phrase with prefix matching so FTS5 operators and punctuation
/// never raise a syntax error.
fn fts_query(query: &str) -> Option<String> {
    let mut parts = Vec::new();
    for raw in query.split_whitespace() {
        if !raw.chars().any(char::is_alphanumeric) {
            continue;
        }
        let mut quoted = String::with_capacity(raw.len() + 3);
        quoted.push('"');
        for ch in raw.chars() {
            if ch == '"' {
                quoted.push('"');
            }
            quoted.push(ch);
        }
        quoted.push_str("\"*");
        parts.push(quoted);
        if parts.len() >= MAX_FTS_TOKENS {
            break;
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Builds a readable single-line snippet from a matched event. Prefixes the
/// tool name when the tool matched or the body is empty.
fn format_snippet(tool: Option<&str>, text: &str, query: &str) -> Option<String> {
    let body = collapse_whitespace(text);
    let tool = tool.map(str::trim).filter(|name| !name.is_empty());
    match (tool, body.is_empty()) {
        (Some(tool), true) => Some(tool.to_owned()),
        (Some(tool), false) if !contains_any_token(&body, query) => Some(format!("{tool}: {body}")),
        (_, false) => Some(body),
        (None, true) => None,
    }
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(256));
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                space = true;
            }
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(ch);
        }
    }
    out
}

fn contains_any_token(haystack: &str, query: &str) -> bool {
    let lower = haystack.to_lowercase();
    query
        .split_whitespace()
        .filter(|token| token.chars().any(char::is_alphanumeric))
        .any(|token| lower.contains(&token.to_lowercase()))
}
