//! Read-only collection of redacted owner prompts from `sheprd-traces` for a
//! bot's `observed_repos`. Never reads raw tool calls, tool outputs, or
//! untrusted external content.

use sheprd_bots::dream::DreamWorkspaceSnippet;
use sheprd_memory::Checkout;
use sheprd_traces::{EventKind, Store as TracesStore};
use std::path::{Path, PathBuf};

/// Maximum sessions inspected per dreaming pass.
const MAX_SESSIONS: usize = 200;
/// Events fetched per page when paging through a session's event log.
const EVENTS_PAGE_SIZE: usize = sheprd_traces::MAX_LIMIT;
/// Maximum pages walked per session (bounds worst-case scan time).
const MAX_PAGES_PER_SESSION: usize = 50;
/// Maximum characters kept per individual owner prompt snippet.
const MAX_PROMPT_CHARS: usize = 500;

/// Result of collecting workspace prompts for a dreaming pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceCollection {
    pub snippets: Vec<DreamWorkspaceSnippet>,
    /// True when more matching prompts existed beyond `max_snippets`.
    pub reached_cap: bool,
    /// Timestamp (Unix seconds) through which prompts were actually consumed.
    /// When `reached_cap` is true, this stops at the last kept snippet so
    /// remaining newer prompts are picked up on the next run instead of skipped.
    pub advanced_through_at: Option<i64>,
}

/// Collect redacted owner prompts from the default `sheprd-traces` store.
pub fn collect_default_workspace_snippets(
    observed_repos: &[String],
    since_secs: Option<i64>,
    max_snippets: usize,
) -> TraceCollection {
    if observed_repos.is_empty() || max_snippets == 0 {
        return TraceCollection::default();
    }
    let Some(path) = sheprd_traces::path() else {
        return TraceCollection::default();
    };
    collect_workspace_snippets_from_path(&path, observed_repos, since_secs, max_snippets)
}

/// Collect redacted owner prompts from a specific `sheprd-traces` database path.
pub fn collect_workspace_snippets_from_path(
    traces_db: &Path,
    observed_repos: &[String],
    since_secs: Option<i64>,
    max_snippets: usize,
) -> TraceCollection {
    if observed_repos.is_empty() || max_snippets == 0 {
        return TraceCollection::default();
    }
    let Ok(Some(store)) = TracesStore::open_read_only(traces_db) else {
        return TraceCollection::default();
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
) -> TraceCollection {
    if observed_repos.is_empty() || max_snippets == 0 {
        return TraceCollection::default();
    }
    let since_ms = since_secs.map(|secs| secs.saturating_mul(1_000));
    let Ok(sessions) = store.sessions(None, MAX_SESSIONS) else {
        return TraceCollection::default();
    };

    // Pre-resolve Git common dirs for absolute observed paths once per pass.
    let observed_common_dirs: Vec<Option<PathBuf>> = observed_repos
        .iter()
        .map(|repo| {
            if is_absolute_repo_path(repo) {
                Checkout::read(Path::new(repo)).map(|c| c.common_dir)
            } else {
                None
            }
        })
        .collect();

    let redactor = sheprd_traces::redact::Redactor::new(std::env::home_dir().as_deref());
    let mut all_snippets = Vec::new();
    for session in sessions {
        if let (Some(cutoff), Some(updated)) = (since_ms, session.updated_at)
            && updated <= cutoff
        {
            continue;
        }
        let Some(ref cwd) = session.cwd else {
            continue;
        };
        let cwd_common = Checkout::read(Path::new(cwd)).map(|c| c.common_dir);
        let Some(matched_repo) = observed_repos
            .iter()
            .zip(&observed_common_dirs)
            .find(|(repo, common)| {
                cwd_matches_observed_repo_with_git(
                    cwd,
                    cwd_common.as_deref(),
                    repo,
                    common.as_deref(),
                )
            })
            .map(|(repo, _)| repo)
        else {
            continue;
        };

        // Page through the entire session event log rather than stopping at the first 200.
        let mut next_seq: i64 = 0;
        for _ in 0..MAX_PAGES_PER_SESSION {
            let Ok(events) = store.events(&session.id, next_seq, EVENTS_PAGE_SIZE) else {
                break;
            };
            if events.is_empty() {
                break;
            }
            let fetched = events.len();
            let last_seq = events.last().map(|e| e.seq).unwrap_or(next_seq);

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
                all_snippets.push(DreamWorkspaceSnippet {
                    repo: matched_repo.clone(),
                    prompt: truncate_chars(&redacted, MAX_PROMPT_CHARS),
                    created_at: event_ms / 1_000,
                });
            }

            if fetched == 0 || last_seq < next_seq {
                break;
            }
            next_seq = last_seq.saturating_add(1);
        }
    }

    // Sort oldest first so capping preserves chronological progress without skipping newer prompts.
    all_snippets.sort_by_key(|s| s.created_at);
    let reached_cap = all_snippets.len() > max_snippets;
    if reached_cap {
        all_snippets.truncate(max_snippets);
    }
    let advanced_through_at = if reached_cap {
        all_snippets.last().map(|s| s.created_at)
    } else {
        None
    };

    TraceCollection {
        snippets: all_snippets,
        reached_cap,
        advanced_through_at,
    }
}

/// Check whether a session working directory belongs to an observed repository
/// entry (absolute path, `owner/repo` slug, or repo basename).
///
/// Absolute paths only match exact/child paths or a verified shared Git common
/// directory (for worktrees)—they NEVER fall through to basename matching.
pub fn cwd_matches_observed_repo(cwd: &str, observed: &str) -> bool {
    let cwd_common = Checkout::read(Path::new(cwd)).map(|c| c.common_dir);
    let obs_common = if is_absolute_repo_path(observed) {
        Checkout::read(Path::new(observed)).map(|c| c.common_dir)
    } else {
        None
    };
    cwd_matches_observed_repo_with_git(cwd, cwd_common.as_deref(), observed, obs_common.as_deref())
}

fn cwd_matches_observed_repo_with_git(
    cwd: &str,
    cwd_common: Option<&Path>,
    observed: &str,
    observed_common: Option<&Path>,
) -> bool {
    let cwd_norm = normalize_slashes(cwd);
    let obs_norm = normalize_slashes(observed);
    if cwd_norm.is_empty() || obs_norm.is_empty() {
        return false;
    }

    // Exact path or subdirectory match (e.g. `/Users/me/code/sheprd` or child folder).
    if cwd_norm == obs_norm
        || cwd_norm
            .strip_prefix(&obs_norm)
            .is_some_and(|rest| rest.starts_with('/'))
    {
        return true;
    }

    // For absolute paths, check verified Git common-dir identity (worktrees of the same repo)
    // and STOP there — never fall through to basename matching against unrelated repos.
    if is_absolute_repo_path(&obs_norm) {
        return matches!((cwd_common, observed_common), (Some(a), Some(b)) if a == b);
    }

    // Relative `owner/repo` or bare repo slug: match trailing path components or
    // worktree folder segments such as `~/.herdr/worktrees/<repo>/...`.
    let repo_name = obs_norm.rsplit('/').next().unwrap_or(&obs_norm);
    if cwd_norm.ends_with(&format!("/{obs_norm}")) {
        return true;
    }
    cwd_norm
        .split('/')
        .any(|segment| !segment.is_empty() && segment.eq_ignore_ascii_case(repo_name))
}

fn is_absolute_repo_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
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
