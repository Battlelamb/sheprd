//! Handing a search that found nothing to an agent: a temporary chat in a
//! new tab here, told the search and every space and agent this window
//! lists on any host, which answers with links that open them. The chat ends
//! by itself once idle (`sheprd-acp --find-file`).

use crate::{
    NavigationTarget, OwnedNavigationTarget, SheprdWindow,
    chat::{StartError, brief::Brief},
    i18n::{Localize, fl},
    sidebar::SpacePulls,
    window::Flash,
};
use gpui::{App, AppContext as _, Context, Window};
use sheprd_chat_protocol::{
    Agent, Settings,
    find::{self, Find, Place, Screen},
};
use sheprd_client::{ConnectTarget, protocol::AgentStatus};
use sheprd_session::{Keeper, Session};
use std::{sync::atomic::AtomicBool, time::SystemTime};

/// Where a finder starts, read while its search still says what was in front.
#[derive(Clone, Debug)]
struct Start {
    agent: Agent,
    /// The settings of the chat in front, when it runs the same agent.
    carry: Option<Settings>,
    /// The host in front, which another one selected meanwhile is not.
    epoch: u64,
}

impl SheprdWindow {
    /// Whether a search may offer an agent: one can start here, and none
    /// asked for is still on its way.
    pub(crate) fn can_ask_agent(&self) -> bool {
        !self.finder_starting && self.may_start_chat()
    }

    /// Starts an agent that looks for `query`, in a tab in front. False, with
    /// the reason shown, when none can start.
    pub(crate) fn ask_agent_to_find(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let query = query.trim();
        if query.is_empty() || !self.can_ask_agent() {
            return false;
        }
        let agents = self.chat_agents();
        let Some(agent) = self
            .suggested_chat_agent(&agents, SystemTime::now())
            .map(|pick| pick.chosen)
        else {
            self.show_flash(Flash::warning(fl!("finder-no-agent")), cx);
            return false;
        };
        let front = self.focused_core_chat_key(window, cx).or_else(|| {
            // Herdr 1's focus says nothing while another space is in front.
            let snapshot = self.live.snapshot.as_ref()?;
            (self.kept_in_front().is_none())
                .then(|| snapshot.focused_pane_id.clone())
                .flatten()
        });
        let carry = front
            .and_then(|pane| self.like_chat(&pane))
            .filter(|(own, _)| *own == agent)
            .map(|(_, settings)| settings);
        let find = Find {
            prompt: find::prompt(query),
            places: find::places(self.finder_places(cx)),
            ask: false,
        };
        let start = Start {
            agent,
            carry,
            epoch: self.selection_epoch,
        };
        self.finder_starting = true;
        self.show_flash(
            Flash::hint(fl!("finder-starting", agent = agent.display_name())),
            cx,
        );
        let written = cx.background_spawn(async move { Brief::find(&find) });
        cx.spawn(async move |this, cx| {
            let brief = match written.await {
                Ok(brief) => brief,
                Err(error) => return finish(&this, Err(error.to_string()), cx),
            };
            let Ok(begun) = this.update(cx, |this, cx| this.begin_finder(&start, &brief, cx))
            else {
                return discard(brief, cx);
            };
            // A chat on another host first gets a copy of the file there.
            let (brief, begun) = match begun {
                Err(StartError::BriefHost(target)) if target.is_remote() => {
                    match cx.background_spawn(copied(brief, target)).await {
                        Ok(brief) => {
                            let Ok(begun) =
                                this.update(cx, |this, cx| this.begin_finder(&start, &brief, cx))
                            else {
                                return discard(brief, cx);
                            };
                            (brief, begun)
                        }
                        Err(error) => return finish(&this, Err(error.to_string()), cx),
                    }
                }
                begun => (brief, begun),
            };
            if begun.is_err() {
                discard(brief, cx);
            }
            finish(&this, begun.map_err(|error| error.localize()), cx);
        })
        .detach();
        true
    }

    /// Opens the finder's tab where the strip's chat button would.
    fn begin_finder(
        &mut self,
        start: &Start,
        brief: &Brief,
        cx: &mut Context<Self>,
    ) -> Result<(), StartError> {
        if self.selection_epoch != start.epoch {
            return Err(StartError::NotConnected);
        }
        let carry = start.carry.as_ref();
        self.chats.brief = Some(brief.clone());
        // Whichever agent looks, the next chat still prefers the one the
        // person last picked.
        let preferred = self.chats.last_started;
        let started = match self.core_chat_group_tab(None, cx) {
            Some(tab) => self.start_core_chat_in_front(start.agent, tab, carry, cx),
            None if self.kept_in_front().is_some() => {
                self.start_kept_core_chat(start.agent, carry, None, true, cx)
            }
            None => self.start_chat(start.agent, None, carry),
        };
        self.chats.brief = None;
        if preferred.is_some() {
            self.chats.last_started = preferred;
        }
        started
    }

    /// A line for every space and agent the window lists, the host in front
    /// first.
    fn finder_places(&self, cx: &App) -> Vec<String> {
        let others = (0..self.endpoints.len()).filter(|index| *index != self.selected_endpoint);
        std::iter::once(self.selected_endpoint)
            .chain(others)
            .flat_map(|index| {
                let sessions = self.sidebar_sessions(index, cx);
                let session = sessions.merged();
                let pulls = self.space_pulls(index, &session, cx);
                let host = &self.endpoints[index];
                let closed = |id: &str| self.is_closed_project_row(&host.id, id, cx);
                places(&session, &pulls, (&host.id, &host.label), closed)
            })
            .collect()
    }

    /// Shows the workspace or pane a finder's link names on the host it
    /// names, whichever is in front.
    pub(crate) fn open_place(
        &mut self,
        host: &str,
        place: &OwnedNavigationTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self
            .endpoints
            .iter()
            .position(|endpoint| endpoint.id == host && endpoint.enabled);
        let shown = index.is_some_and(|index| match place {
            NavigationTarget::Workspace(id) => {
                self.activate_sidebar_workspace(host, id, window, cx)
            }
            NavigationTarget::Pane(pane) => match crate::chat::core_pane::terminal_of(pane) {
                Some(terminal) => self.show_core_terminal_on(index, &terminal, window, cx),
                None => {
                    let shown = self.navigate_endpoint(host, place.as_deref(), cx);
                    if shown {
                        self.reveal_herdr_pane(pane);
                    }
                    shown
                }
            },
            NavigationTarget::Tab(_) => false,
        });
        if !shown {
            self.show_flash(Flash::warning(fl!("finder-link-gone")), cx);
        }
        cx.notify();
    }
}

/// Copies `brief` to `target`, where its chat runs; one that does not get
/// there is deleted.
async fn copied(brief: Brief, target: ConnectTarget) -> Result<Brief, crate::chat::brief::Error> {
    let copied = crate::chat::brief::stage(&brief, &target, &AtomicBool::new(false));
    if copied.is_err() {
        brief.discard();
    }
    copied
}

fn discard(brief: Brief, cx: &gpui::AsyncApp) {
    cx.background_spawn(async move { brief.discard() }).detach();
}

/// Lets the next search ask, saying why this one's agent did not start.
fn finish(
    this: &gpui::WeakEntity<SheprdWindow>,
    started: Result<(), String>,
    cx: &mut gpui::AsyncApp,
) {
    let _ = this.update(cx, |this, cx| {
        this.finder_starting = false;
        if let Err(error) = started {
            this.show_flash(Flash::warning(fl!("chat-start-failed", error = error)), cx);
        }
        cx.notify();
    });
}

/// A line for each space of `session` and, under it, each of its agents, on
/// the host with this id and label.
fn places(
    session: &Session,
    pulls: &SpacePulls,
    (host, label): (&str, &str),
    closed: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    for workspace in &session.workspaces {
        let held: Vec<String> = pulls
            .get(&workspace.id)
            .into_iter()
            .flatten()
            .map(|pull| format!("PR {}", pull.text()))
            .collect();
        let branch = named("branch", workspace.branch.as_deref().unwrap_or_default());
        let space = named("space", &workspace.label);
        let mut fields = vec![space.as_str(), branch.as_str()];
        fields.extend(held.iter().map(String::as_str));
        fields.extend([workspace.cwd.as_str(), label]);
        if closed(&workspace.id) {
            fields.push("closed"); // i18n: data
        }
        lines.push(
            Place {
                fields: &fields,
                screen: Screen::Workspace(&workspace.id),
                on: host,
            }
            .line(),
        );
        let agents = session
            .agents
            .iter()
            .filter(|agent| agent.workspace == workspace.id);
        for agent in agents {
            let pane = match workspace.keeper {
                Keeper::Herdr1 => agent.pane.clone(),
                Keeper::App => format!("core:{}", agent.pane),
            };
            lines.push(
                Place {
                    fields: &[
                        agent.name.as_str(),
                        agent.identity.as_deref().unwrap_or_default(),
                        status(agent.status),
                        &space,
                        label,
                    ],
                    screen: Screen::Pane(&pane),
                    on: host,
                }
                .line(),
            );
        }
    }
    lines
}

/// `kind text`, or nothing for a blank text. Read by an agent, so English.
fn named(kind: &str, text: &str) -> String {
    if text.trim().is_empty() {
        String::new()
    } else {
        format!("{kind} {text}")
    }
}

fn status(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Blocked => "needs the person", // i18n: data
        AgentStatus::Working => "working",          // i18n: data
        AgentStatus::Done => "done",                // i18n: data
        AgentStatus::Idle => "idle",                // i18n: data
        AgentStatus::Unknown => "",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
