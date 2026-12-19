//! Synced trace search for the sidebar: instant matches over the in-memory
//! recent snapshot merged with debounced SQLite metadata + `events_fts`
//! full-text search off the UI thread, following the active sidebar tag tab
//! and device scope.

use super::{Hit, Kind, Target, excerpt, find};
use crate::{
    SheprdWindow,
    endpoint::Endpoint,
    menu::DeviceScope,
    teleport::Host,
    traces::{
        agent_label,
        service::{Service, Snapshot, Status},
    },
};
use gpui::{Context, Task};
use sheprd_control_protocol::protocol::app::TraceFilter;
use sheprd_traces::{SearchQuery, Session, SessionMatch};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ops::Range,
    time::Duration,
};

/// Maximum synced trace hits returned per query.
pub(super) const TRACE_LIMIT: usize = 50;
/// Short debounce before firing a SQLite FTS query while typing.
const DEBOUNCE: Duration = Duration::from_millis(80);
/// Delay before showing the "searching traces" indicator to avoid flicker.
const LOADING_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TraceSearchKey {
    pub query: String,
    pub hosts: Option<Vec<String>>,
}

#[derive(Default)]
pub(in crate::sidebar) struct TraceSearchState {
    pub(super) key: Option<TraceSearchKey>,
    pub(super) results: Vec<SessionMatch>,
    pub(super) loading: bool,
    pub(super) show_loading: bool,
    pub(super) failed: bool,
    task: Option<Task<()>>,
    loading_task: Option<Task<()>>,
}

impl TraceSearchState {
    pub(super) fn clear(&mut self) {
        self.key = None;
        self.results.clear();
        self.loading = false;
        self.show_loading = false;
        self.failed = false;
        self.task = None;
        self.loading_task = None;
    }

    pub(in crate::sidebar) fn is_loading(&self) -> bool {
        self.loading
    }

    pub(super) fn show_loading(&self) -> bool {
        self.loading && self.show_loading
    }

    pub(super) fn is_failed(&self) -> bool {
        self.failed
    }

    pub(super) fn matches_for(&self, query: &str, hosts: Option<&[String]>) -> &[SessionMatch] {
        let Some(key) = &self.key else {
            return &[];
        };
        if key.query == query && key.hosts.as_deref() == hosts {
            &self.results
        } else {
            &[]
        }
    }
}

/// Builds deduplicated trace `Hit`s from the instant in-memory snapshot and
/// completed SQLite (`sessions` + `events_fts`) matches.
pub(super) fn trace_hits(
    query: &str,
    multi_host: bool,
    in_memory: &[&Session],
    db_matches: &[SessionMatch],
    limit: usize,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut seen = HashSet::new();

    for session in in_memory {
        if hits.len() >= limit {
            return hits;
        }
        if let Some(hit) = match_session_metadata(session, query, multi_host)
            && seen.insert(session.id.clone())
        {
            hits.push(hit);
        }
    }

    for matched in db_matches {
        if hits.len() >= limit {
            break;
        }
        if !seen.insert(matched.session.id.clone()) {
            continue;
        }
        if let Some(snippet) = matched.snippet.as_deref() {
            hits.push(snippet_hit(&matched.session, snippet, query, multi_host));
        } else if let Some(hit) = match_session_metadata(&matched.session, query, multi_host) {
            hits.push(hit);
        } else {
            hits.push(fallback_hit(&matched.session, query, multi_host));
        }
    }
    hits
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TraceField {
    Title,
    Branch,
    Cwd,
    Model,
    Host,
    Agent,
}

fn match_session_metadata(session: &Session, query: &str, multi_host: bool) -> Option<Hit> {
    let agent = agent_label(session.agent);
    let candidates: [(Option<&str>, TraceField); 6] = [
        (session.title.as_deref(), TraceField::Title),
        (session.branch.as_deref(), TraceField::Branch),
        (session.cwd.as_deref(), TraceField::Cwd),
        (session.model.as_deref(), TraceField::Model),
        (Some(session.host.as_str()), TraceField::Host),
        (Some(agent.as_str()), TraceField::Agent),
    ];
    for (value, field) in candidates {
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            continue;
        };
        if let Some(range) = find(value, query) {
            let (text, range) = excerpt(value, range);
            return Some(Hit {
                kind: Kind::Trace,
                target: Target::Trace(Box::new(session.clone())),
                text,
                range,
                context: trace_context(session, multi_host, Some(field)),
                status: None,
            });
        }
    }
    // Also match the raw agent identifier (e.g. "claude" vs localized label).
    let raw_agent = session.agent.name();
    if let Some(range) = find(raw_agent, query) {
        return Some(Hit {
            kind: Kind::Trace,
            target: Target::Trace(Box::new(session.clone())),
            text: raw_agent.to_owned(),
            range,
            context: trace_context(session, multi_host, Some(TraceField::Agent)),
            status: None,
        });
    }
    None
}

fn snippet_hit(session: &Session, snippet: &str, query: &str, multi_host: bool) -> Hit {
    let range = find(snippet, query)
        .or_else(|| find_first_token(snippet, query))
        .unwrap_or(0..0);
    let (text, range) = if range.is_empty() {
        (snippet.to_owned(), range)
    } else {
        excerpt(snippet, range)
    };
    Hit {
        kind: Kind::Trace,
        target: Target::Trace(Box::new(session.clone())),
        text,
        range,
        context: trace_context(session, multi_host, None),
        status: None,
    }
}

fn fallback_hit(session: &Session, query: &str, multi_host: bool) -> Hit {
    let title = session
        .title
        .as_deref()
        .filter(|t| !t.is_empty())
        .or(session.cwd.as_deref())
        .unwrap_or(&session.id);
    let range = find_first_token(title, query).unwrap_or(0..0);
    let (text, range) = if range.is_empty() {
        (title.to_owned(), range)
    } else {
        excerpt(title, range)
    };
    Hit {
        kind: Kind::Trace,
        target: Target::Trace(Box::new(session.clone())),
        text,
        range,
        context: trace_context(session, multi_host, Some(TraceField::Title)),
        status: None,
    }
}

/// Finds the first matching whitespace-separated query token in `text`, used
/// when FTS5 matches multi-word queries that are non-contiguous in the snippet.
fn find_first_token(text: &str, query: &str) -> Option<Range<usize>> {
    query
        .split_whitespace()
        .filter(|token| token.chars().any(char::is_alphanumeric))
        .find_map(|token| find(text, token))
}

fn trace_context(session: &Session, multi_host: bool, matched: Option<TraceField>) -> String {
    let agent = agent_label(session.agent);
    let mut parts: Vec<String> = Vec::new();
    if (multi_host || matched == Some(TraceField::Host))
        && matched != Some(TraceField::Host)
        && !session.host.is_empty()
    {
        parts.push(session.host.clone());
    }
    if matched != Some(TraceField::Agent) && !agent.is_empty() {
        parts.push(agent);
    }
    match matched {
        Some(TraceField::Title) => {
            if let Some(branch) = session.branch.as_deref().filter(|b| !b.is_empty()) {
                parts.push(branch.to_owned());
            } else if let Some(folder) = session.cwd.as_deref().and_then(folder_name) {
                parts.push(folder.to_owned());
            }
        }
        _ => {
            if let Some(title) = session.title.as_deref().filter(|t| !t.is_empty()) {
                parts.push(title.to_owned());
            } else if let Some(folder) = session.cwd.as_deref().and_then(folder_name) {
                parts.push(folder.to_owned());
            }
        }
    }
    parts.join(" · ")
}

fn folder_name(cwd: &str) -> Option<&str> {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
}

fn endpoint_trace_host_id<'a>(endpoint: &Endpoint, snapshot: &'a Snapshot) -> Option<&'a str> {
    if endpoint.id == crate::endpoint::LOCAL {
        return snapshot.local_host.as_deref();
    }
    let host = Host::new(&endpoint.connection.target).ok()?;
    if host.is_local() {
        snapshot.local_host.as_deref()
    } else {
        snapshot
            .routes
            .get(&host.machine_identity())
            .map(String::as_str)
    }
}

impl SheprdWindow {
    /// Allowed trace `host_id`s for sidebar search, following the active tag
    /// tab and device scope. `None` means all synced hosts.
    pub(super) fn trace_search_hosts(&self) -> Option<Vec<String>> {
        let tag = self.device_tag_filter.as_deref();
        let all_devices = self.device_filter == DeviceScope::All;
        if tag.is_none() && all_devices {
            return None;
        }
        let Status::Ready(snapshot) = &self.traces.status else {
            return Some(Vec::new());
        };
        let mut endpoint_by_host: BTreeMap<&str, &str> = BTreeMap::new();
        for endpoint in &self.endpoints {
            if let Some(host_id) = endpoint_trace_host_id(endpoint, snapshot) {
                endpoint_by_host.insert(host_id, &endpoint.id);
            }
        }
        let mut ids = BTreeSet::new();
        if all_devices {
            let tag = tag?;
            let filter = TraceFilter::Tag {
                tag: tag.to_owned(),
            };
            for host in &snapshot.hosts {
                let allowed = match endpoint_by_host.get(host.id.as_str()) {
                    Some(endpoint_id) if self.device_tags.record(endpoint_id).is_some() => {
                        self.device_tags.has(endpoint_id, tag)
                    }
                    _ => filter.includes(&host.id, &snapshot.hosts),
                };
                if allowed {
                    ids.insert(host.id.clone());
                }
            }
            for endpoint in &self.endpoints {
                if self.device_tags.has(&endpoint.id, tag)
                    && let Some(host_id) = endpoint_trace_host_id(endpoint, snapshot)
                {
                    ids.insert(host_id.to_owned());
                }
            }
        } else {
            for endpoint in &self.endpoints {
                if !self.device_filter.shows(&endpoint.id) {
                    continue;
                }
                if tag.is_some_and(|tag| !self.device_tags.has(&endpoint.id, tag)) {
                    continue;
                }
                if let Some(host_id) = endpoint_trace_host_id(endpoint, snapshot) {
                    ids.insert(host_id.to_owned());
                }
            }
        }
        Some(ids.into_iter().collect())
    }

    /// Synced trace hits for `query`, merging instant in-memory matches with
    /// completed background SQLite + `events_fts` matches.
    pub(super) fn sidebar_search_trace_hits(&self, query: &str, limit: usize) -> Vec<Hit> {
        let hosts = self.trace_search_hosts();
        let Status::Ready(snapshot) = &self.traces.status else {
            let db = self
                .sidebar_search
                .traces
                .matches_for(query, hosts.as_deref());
            return trace_hits(query, true, &[], db, limit);
        };
        let multi_host = snapshot.hosts.len() > 1 || self.endpoints.len() > 1;
        let allowed_set: Option<HashSet<&str>> = hosts
            .as_ref()
            .map(|ids| ids.iter().map(String::as_str).collect());
        let in_memory: Vec<&Session> = snapshot
            .sessions
            .iter()
            .filter(|session| {
                allowed_set
                    .as_ref()
                    .is_none_or(|allowed| allowed.contains(session.host_id.as_str()))
            })
            .collect();
        let db = self
            .sidebar_search
            .traces
            .matches_for(query, hosts.as_deref());
        trace_hits(query, multi_host, &in_memory, db, limit)
    }

    /// Schedules a debounced background SQLite + `events_fts` search for the
    /// active sidebar query and host/tag scope, cancelling any stale search.
    pub(crate) fn refresh_sidebar_trace_search(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.sidebar_search.query().map(str::to_owned) else {
            self.sidebar_search.traces.clear();
            return;
        };
        let hosts = self.trace_search_hosts();
        let key = TraceSearchKey { query, hosts };
        if self.sidebar_search.traces.key.as_ref() == Some(&key) {
            return;
        }
        self.schedule_sidebar_trace_search(key, cx);
    }

    /// Re-runs the background trace search even when the key matches, used
    /// when a new trace snapshot arrives while a search is open.
    pub(crate) fn rerun_sidebar_trace_search(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.sidebar_search.query().map(str::to_owned) else {
            self.sidebar_search.traces.clear();
            return;
        };
        let key = TraceSearchKey {
            query,
            hosts: self.trace_search_hosts(),
        };
        self.schedule_sidebar_trace_search(key, cx);
    }

    fn schedule_sidebar_trace_search(&mut self, key: TraceSearchKey, cx: &mut Context<Self>) {
        if key.hosts.as_ref().is_some_and(Vec::is_empty) {
            self.sidebar_search.traces.clear();
            self.sidebar_search.traces.key = Some(key);
            return;
        }
        let Some(readers) = cx.try_global::<Service>().and_then(Service::read_pool) else {
            self.sidebar_search.traces.clear();
            self.sidebar_search.traces.key = Some(key);
            return;
        };
        let keep_existing = self.sidebar_search.traces.key.as_ref() == Some(&key)
            && !self.sidebar_search.traces.loading;
        let state = &mut self.sidebar_search.traces;
        state.key = Some(key.clone());
        if !keep_existing {
            state.results.clear();
            state.failed = false;
        }
        state.loading = !keep_existing;
        state.show_loading = false;
        state.loading_task = if keep_existing {
            None
        } else {
            let loading_key = key.clone();
            Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOADING_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.sidebar_search.traces;
                    if state.loading && state.key.as_ref() == Some(&loading_key) {
                        state.show_loading = true;
                        cx.notify();
                    }
                });
            }))
        };

        let run_key = key;
        state.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let query = run_key.query.clone();
            let hosts = run_key.hosts.clone();
            let read = cx.background_executor().spawn(async move {
                let host_refs: Option<Vec<&str>> = hosts
                    .as_ref()
                    .map(|ids| ids.iter().map(String::as_str).collect());
                readers
                    .with_read_only(|store| {
                        store.search_sessions(&SearchQuery {
                            query: &query,
                            hosts: host_refs.as_deref(),
                            limit: TRACE_LIMIT,
                        })
                    })
                    .map(Option::unwrap_or_default)
            });
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.sidebar_search.traces;
                if state.key.as_ref() != Some(&run_key) {
                    return;
                }
                state.loading = false;
                state.show_loading = false;
                state.loading_task = None;
                state.task = None;
                match result {
                    Ok(matches) => {
                        state.results = matches;
                        state.failed = false;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "sidebar trace search failed");
                        state.results.clear();
                        state.failed = true;
                    }
                }
                cx.notify();
            });
        }));
    }
}
