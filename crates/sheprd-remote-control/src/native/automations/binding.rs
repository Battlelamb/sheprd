//! Host-projected, session-specific destinations. Never expose a socket
//! address, transcript, session identifier or credential to an automation.
use super::{Shared, Status, Target, changed, clean, targets};
use serde::{Deserialize, Serialize};
use sheprd_automation::{Watch, chat_key};

#[derive(Serialize)]
pub(super) struct Conversation {
    id: String,
    pane: String,
    agent: String,
    label: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub workspace: String,
    pub cwd: String,
    pub branch: String,
    pub chat: Option<String>,
    pub watch: Option<Watch>,
}

pub(super) fn inventory(state: &Shared, status: &Status) -> Vec<Target> {
    let layout = state.hub.layout();
    let mut list = targets(&layout, &status.repos);
    for t in &mut list {
        let Some(ws) = layout.workspaces.iter().find(|w| w.id == t.workspace) else {
            continue;
        };
        for row in ws.chats.iter().take(64) {
            let Some((endpoint, chat)) = state.hub.chat_with_endpoint(&row.pane) else {
                continue;
            };
            if endpoint != row.endpoint || !chat.summary().connected {
                continue;
            }
            if let Some((id, agent)) = chat.read(|transcript| {
                if transcript
                    .session
                    .as_ref()?
                    .cwd
                    .as_deref()
                    .is_some_and(|cwd| std::path::Path::new(cwd) != std::path::Path::new(&t.cwd))
                {
                    return None;
                }
                chat_key(&endpoint, transcript)
                    .map(|key| (key, transcript.agent.to_ascii_lowercase()))
            }) {
                t.chats.push(Conversation {
                    id,
                    pane: row.pane.clone(),
                    agent,
                    label: clean(&row.title, 128),
                });
            }
        }
    }
    list
}

impl Binding {
    pub(super) fn validate(
        &self,
        state: &Shared,
        status: &Status,
        repo: &str,
        agent: &str,
    ) -> super::Result<()> {
        let list = inventory(state, status);
        let target = list
            .iter()
            .find(|t| {
                t.workspace == self.workspace
                    && t.repo == repo
                    && t.cwd == self.cwd
                    && t.branch.as_ref() == Some(&self.branch)
            })
            .ok_or_else(changed)?;
        if let Some(id) = &self.chat
            && !target.chats.iter().any(|c| c.id == *id && c.agent == agent)
        {
            return Err(changed());
        }
        if let Some(w) = &self.watch {
            let layout = state.hub.layout();
            let ws = layout
                .workspaces
                .iter()
                .find(|ws| ws.id == target.workspace)
                .ok_or_else(changed)?;
            let pulls = state.pull_requests.borrow();
            let pr =
                super::super::model::pull_request(&pulls, &layout.boot, ws).ok_or_else(changed)?;
            if pr.state != crate::control::pull_requests::State::Open
                || pr.number != w.number
                || !pr.url.eq_ignore_ascii_case(&format!(
                    "https://github.com/{}/pull/{}",
                    w.slug, w.number
                ))
                || pr.branch != self.branch
                || pr.head_oid.is_empty()
                || gix::open(&self.cwd)
                    .ok()
                    .and_then(|git| git.head_id().ok().map(|id| id.to_string()))
                    .as_ref()
                    != Some(&pr.head_oid)
            {
                return Err(changed());
            }
        }
        Ok(())
    }
}
