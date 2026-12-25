//! Matching live agent sessions across visible hosts in sidebar search.

use super::{Hit, Kind, Target, excerpt, find};
use crate::{
    SheprdWindow,
    sidebar::{
        AgentTarget,
        agents::listed::{Listed, listed_agents},
    },
};
use sheprd_client::protocol::AgentStatus;

/// A live agent session as sidebar search sees it.
#[derive(Clone, Debug)]
pub(super) struct SessionEntry<'a> {
    pub endpoint_id: &'a str,
    pub host_label: &'a str,
    /// Display name shown on the agent row (`display_agent` on Herdr 1, or
    /// `agent.name` on Herdr 2).
    pub name: &'a str,
    /// Additional session titles/summaries carried by the daemon (Herdr 1's
    /// `name`, `title`, and `terminal_title_stripped`, or Herdr 2's terminal
    /// title).
    pub titles: Vec<&'a str>,
    pub pane: Option<String>,
    pub identity: Option<&'a str>,
    pub workspace: Option<&'a str>,
    pub tab: Option<&'a str>,
    pub status: AgentStatus,
    pub target: AgentTarget,
}

/// Every live session matching `query`, capped at `limit`.
pub(super) fn search_sessions(
    query: &str,
    multi: bool,
    sessions: &[SessionEntry<'_>],
    limit: usize,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    for entry in sessions {
        if hits.len() >= limit {
            break;
        }
        let Some((text, range, matched_detail)) = match_session(entry, query) else {
            continue;
        };
        let (text, range) = excerpt(&text, range);
        hits.push(Hit {
            kind: Kind::Session,
            target: Target::Session {
                endpoint: entry.endpoint_id.to_owned(),
                target: entry.target.clone(),
            },
            text,
            range,
            context: session_context(entry, multi, matched_detail),
            status: Some(entry.status),
        });
    }
    hits
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchedField {
    Title,
    Name,
    Pane,
    Tab,
    Identity,
    Workspace,
}

fn match_session(
    entry: &SessionEntry<'_>,
    query: &str,
) -> Option<(String, std::ops::Range<usize>, MatchedField)> {
    for title in &entry.titles {
        if !title.is_empty()
            && let Some(range) = find(title, query)
        {
            return Some(((*title).to_owned(), range, MatchedField::Title));
        }
    }
    if let Some(range) = find(entry.name, query) {
        return Some((entry.name.to_owned(), range, MatchedField::Name));
    }
    if let Some(pane) = entry.pane.as_deref()
        && let Some(range) = find(pane, query)
    {
        return Some((pane.to_owned(), range, MatchedField::Pane));
    }
    if let Some(tab) = entry.tab
        && let Some(range) = find(tab, query)
    {
        return Some((tab.to_owned(), range, MatchedField::Tab));
    }
    if let Some(identity) = entry.identity
        && let Some(range) = find(identity, query)
    {
        let lead = entry
            .titles
            .first()
            .copied()
            .filter(|title| !title.is_empty())
            .unwrap_or(entry.name);
        if lead.is_empty() {
            return Some((identity.to_owned(), range, MatchedField::Identity));
        }
        let prefix = format!("{lead} · ");
        let start = prefix.len() + range.start;
        let end = prefix.len() + range.end;
        return Some((
            format!("{prefix}{identity}"),
            start..end,
            MatchedField::Identity,
        ));
    }
    if let Some(workspace) = entry.workspace
        && let Some(range) = find(workspace, query)
    {
        return Some((workspace.to_owned(), range, MatchedField::Workspace));
    }
    None
}

fn session_context(entry: &SessionEntry<'_>, multi: bool, matched: MatchedField) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if multi && !entry.host_label.is_empty() {
        parts.push(entry.host_label);
    }
    if matched != MatchedField::Name && !entry.name.is_empty() {
        parts.push(entry.name);
    }
    if matched != MatchedField::Workspace
        && let Some(workspace) = entry.workspace
        && !workspace.is_empty()
    {
        parts.push(workspace);
    }
    if matched != MatchedField::Tab
        && let Some(tab) = entry.tab
        && !tab.is_empty()
    {
        parts.push(tab);
    }
    if matched != MatchedField::Identity
        && let Some(identity) = entry.identity
        && !identity.is_empty()
        && !entry.name.eq_ignore_ascii_case(identity)
    {
        parts.push(identity);
    }
    parts.join(" · ")
}

fn agent_titles<'a>(agent: &Listed<'a>) -> Vec<&'a str> {
    let mut titles = Vec::new();
    let mut push = |candidate: Option<&'a str>| {
        if let Some(text) = candidate.map(str::trim).filter(|t| !t.is_empty())
            && !titles.contains(&text)
        {
            titles.push(text);
        }
    };
    match agent {
        Listed::Herdr1 { agent, .. } => {
            push(agent.name.as_deref());
            push(agent.title.as_deref());
            push(agent.terminal_title_stripped.as_deref());
        }
        Listed::Core(core) => {
            if let Some(info) = core.info {
                push(info.title.as_deref());
            }
        }
    }
    titles
}

impl SheprdWindow {
    /// Live agent sessions across every currently visible device (following
    /// device scope and active tag tab), in the sidebar's agent order.
    pub(super) fn sidebar_search_session_hits(
        &self,
        query: &str,
        multi: bool,
        limit: usize,
        cx: &gpui::App,
    ) -> Vec<Hit> {
        let lives: Vec<_> = self.listed_lives().collect();
        let cores: Vec<_> = lives
            .iter()
            .filter_map(|(index, _)| self.listed_core_agents(*index))
            .collect();
        let agents: Vec<(usize, Listed<'_>)> = listed_agents(lives, cores, self.agent_sort);
        let entries: Vec<SessionEntry<'_>> = agents
            .into_iter()
            .filter_map(|(index, agent)| {
                let endpoint = self.endpoints.get(index)?;
                let (workspace, tab) = agent
                    .place()
                    .map_or((None, None), |(workspace, tab)| (Some(workspace), tab));
                Some(SessionEntry {
                    endpoint_id: &endpoint.id,
                    host_label: &endpoint.label,
                    name: agent.name(),
                    titles: agent_titles(&agent),
                    pane: agent.pane(self.core_agent_pane_name(&agent, cx)),
                    identity: agent.identity(),
                    workspace,
                    tab,
                    status: agent.status(),
                    target: agent.target(),
                })
            })
            .collect();
        search_sessions(query, multi, &entries, limit)
    }
}
