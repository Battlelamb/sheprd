//! Read-only collection of redacted owner prompts from `sheprd-traces` for a
//! bot's `observed_repos`. Never reads raw tool calls, tool outputs, or
//! untrusted external content.

use sheprd_bots::dream::DreamWorkspaceSnippet;
use sheprd_traces::{EventKind, Store as TracesStore};
use std::path::Path;

/// Maximum sessions inspected per dreaming pass.
const MAX_SESSIONS: usize = 200;
/// Maximum events inspected per matching session.
const MAX_EVENTS_PER_SESSION: usize = 200;
/// Maximum characters kept per individual owner prompt snippet.
const MAX_PROMPT_CHARS: usize = 500;

/// Collect redacted owner prompts from the default `sheprd-traces` store.
///
/// Returns an empty list if the traces database does not exist yet or cannot
/// be opened read-only.
pub fn collect_default_workspace_snippets(
    observed_repos: &[String],
    since_secs: Option<i64>,
    max_snippets: usize,
) -> Vec<DreamWorkspaceSnippet> {
    if observed_repos.is_empty() || max_snippets == 0 {
        return Vec::new();
    }
    let Some(path) = sheprd_traces::path() else {
        return Vec::new();
    };
    collect_workspace_snippets_from_path(&path, observed_repos, since_secs, max_snippets)
}

/// Collect redacted owner prompts from a specific `sheprd-traces` database path.
pub fn collect_workspace_snippets_from_path(
    traces_db: &Path,
    observed_repos: &[String],
    since_secs: Option<i64>,
    max_snippets: usize,
) -> Vec<DreamWorkspaceSnippet> {
    if observed_repos.is_empty() || max_snippets == 0 {
        return Vec::new();
    }
    let Ok(Some(store)) = TracesStore::open_read_only(traces_db) else {
        return Vec::new();
    };
    collect_workspace_snippets(&store, observed_repos, since_secs, max_snippets)
}

/// Collect redacted owner prompts (`EventKind::User` only) from `store` for
/// sessions whose `cwd` matches any entry in `observed_repos`, strictly after
/// `since_secs` (Unix epoch seconds).
pub fn collect_workspace_snippets(
    store: &TracesStore,
    observed_repos: &[String],
    since_secs: Option<i64>,
    max_snippets: usize,
) -> Vec<DreamWorkspaceSnippet> {
    if observed_repos.is_empty() || max_snippets == 0 {
        return Vec::new();
    }
    let since_ms = since_secs.map(|secs| secs.saturating_mul(1_000));
    let Ok(sessions) = store.sessions(None, MAX_SESSIONS) else {
        return Vec::new();
    };

    let redactor = sheprd_traces::redact::Redactor::new(std::env::home_dir().as_deref());
    let mut snippets = Vec::new();
    for session in sessions {
        if let (Some(cutoff), Some(updated)) = (since_ms, session.updated_at)
            && updated <= cutoff
        {
            continue;
        }
        let Some(ref cwd) = session.cwd else {
            continue;
        };
        let Some(matched_repo) = observed_repos
            .iter()
            .find(|repo| cwd_matches_observed_repo(cwd, repo))
        else {
            continue;
        };

        let Ok(events) = store.events(&session.id, 0, MAX_EVENTS_PER_SESSION) else {
            continue;
        };
        for event in events {
            // Security boundary: ONLY owner-authored user prompts, NEVER tool calls/results.
            if event.kind != EventKind::User {
                continue;
            }
            let event_ms = event.at.or(session.updated_at).unwrap_or(0);
            if let Some(cutoff) = since_ms
                && event_ms <= cutoff
            {
                continue;
            }
            let raw = event.text.trim();
            if raw.is_empty() || sheprd_memory::check_text(raw).is_err() {
                continue;
            }
            let redacted = redactor.redact(raw);
            if redacted.is_empty() || sheprd_memory::check_text(&redacted).is_err() {
                continue;
            }
            snippets.push(DreamWorkspaceSnippet {
                repo: matched_repo.clone(),
                prompt: truncate_chars(&redacted, MAX_PROMPT_CHARS),
                created_at: event_ms / 1_000,
            });
            if snippets.len() >= max_snippets {
                break;
            }
        }
        if snippets.len() >= max_snippets {
            break;
        }
    }

    snippets.sort_by_key(|s| s.created_at);
    snippets
}

/// Check whether a session working directory belongs to an observed repository
/// entry (which may be an absolute path, `owner/repo` slug, or repo basename).
pub fn cwd_matches_observed_repo(cwd: &str, observed: &str) -> bool {
    let cwd_norm = normalize_slashes(cwd);
    let obs_norm = normalize_slashes(observed);
    if cwd_norm.is_empty() || obs_norm.is_empty() {
        return false;
    }

    // Exact path or subdirectory match (e.g. `/Users/me/code/sheprd` or worktree child).
    if cwd_norm == obs_norm
        || cwd_norm
            .strip_prefix(&obs_norm)
            .is_some_and(|rest| rest.starts_with('/'))
    {
        return true;
    }

    // `owner/repo` or plain `repo` slug: match trailing path components or worktree dirs
    // such as `~/.herdr/worktrees/<repo>/...`.
    let repo_name = obs_norm.rsplit('/').next().unwrap_or(&obs_norm);
    if cwd_norm.ends_with(&format!("/{obs_norm}")) {
        return true;
    }
    cwd_norm
        .split('/')
        .any(|segment| !segment.is_empty() && segment.eq_ignore_ascii_case(repo_name))
}

fn normalize_slashes(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}
