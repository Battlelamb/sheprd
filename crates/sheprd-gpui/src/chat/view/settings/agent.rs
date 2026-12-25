//! The composer's agent button: in a chat that may switch agents
//! (`sheprd-acp --choose`; while a turn runs, for the next prompt), it names the agent
//! running and opens a menu of the others installed where the chat runs.

use super::super::super::chats::{ChatPane, Menu};
use crate::{
    SheprdWindow,
    chat::short_text,
    config::{ChatAgents, Config, preferences::Preference},
    i18n::fl,
    icons::AgentIcon,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{Agent, Command, Status, Transcript};
use sheprd_usage::pick::pick;

/// The agent's mark on the button and in the menu.
const MARK: f32 = 12.;

/// The agents the chat could switch to that `allowed` offers, the running
/// one among them whether offered or not, when there is more than one to
/// choose from.
pub(super) fn offered(
    transcript: &Transcript,
    allowed: &ChatAgents,
) -> Option<(Vec<Agent>, Option<Agent>)> {
    let harnesses = transcript.harnesses.as_ref()?;
    let agents: Vec<Agent> = harnesses
        .available
        .iter()
        .copied()
        .filter(|&agent| allowed.allows(agent) || harnesses.current == Some(agent))
        .collect();
    (agents.len() > 1).then_some((agents, harnesses.current))
}

/// The agent picked while the turn now running ran, which the chat switches
/// to once that turn ends: none once it ended, the chat runs it, or the
/// program refused the switch.
pub(in crate::chat) fn pending(chat: &ChatPane) -> Option<Agent> {
    let (agent, started_ms, command) = chat.pending_agent?;
    let transcript = chat.session.transcript();
    let turn = transcript
        .turn
        .filter(|_| transcript.status == Status::Working)?;
    let current = transcript.harnesses.as_ref()?.current;
    (turn.started_ms == started_ms && current != Some(agent) && !chat.session.refused(command))
        .then_some(agent)
}

/// `agent`'s mark, found by its name as on the command line: the transcript
/// carries the display name, which names no mark.
fn mark(agent: Option<Agent>) -> AgentIcon {
    AgentIcon::from_identity(agent.map(Agent::name))
}

impl SheprdWindow {
    /// The agent allowlist for `chat`: local chats follow `[chat] agents`;
    /// remote chats follow that host's `[chat.host_agents]` entry or allow
    /// every agent installed on the host.
    fn chat_agents_allowed(&self, chat: &ChatPane) -> &ChatAgents {
        let host = crate::config::chat::route_host_key(&chat.target.route);
        self.config.chat.agents_for_host(host.as_deref())
    }

    /// The button that opens the agent menu, while the chat offers one.
    pub(super) fn render_chat_agent_button(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let transcript = chat.session.transcript();
        let (_, current) = offered(transcript, self.chat_agents_allowed(chat))?;
        let next = pending(chat);
        let (shown, name, hint) = match next {
            Some(agent) => {
                let name = agent.display_name().to_owned();
                let hint = fl!("chat-pick-next-prompt-hint", agent = name.clone());
                (Some(agent), name, hint)
            }
            None => (current, transcript.agent.clone(), transcript.agent.clone()),
        };
        let pane = chat.target.pane_id.clone();
        Some(
            self.chat_header_button("chat-agent-picker".into())
                .tooltip(self.chat_setting_hint(&fl!("chat-settings-agent"), &hint))
                .child(mark(shown).element(MARK, self.theme.foreground))
                .flex_shrink_1()
                .min_w(px(46.))
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(160.))
                        .truncate()
                        .child(crate::notifications::safe_text(&name, 80)),
                )
                .when(next.is_some(), |button| {
                    button.child(
                        div()
                            .id("chat-agent-next-prompt")
                            .debug_selector(|| "chat-agent-next-prompt".into())
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(rgb(self.theme.subtext()))
                            .child(fl!("chat-pick-next-prompt")),
                    )
                })
                .child(
                    svg()
                        .path("icons/chevron-down.svg")
                        .flex_none()
                        .size(px(10.))
                        .text_color(rgb(self.theme.subtext())),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.toggle_chat_menu(&pane, Menu::Agent, window, cx);
                })),
        )
    }

    /// The agent menu's rows, one per agent offered, shaped by `row`.
    pub(super) fn chat_agent_rows(
        &self,
        chat: &ChatPane,
        row: impl Fn(usize, bool) -> Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let transcript = chat.session.transcript();
        let Some((agents, current)) = offered(transcript, self.chat_agents_allowed(chat)) else {
            return Vec::new();
        };
        let current = pending(chat).or(current);
        let pane_id = chat.target.pane_id.clone();
        agents
            .into_iter()
            .enumerate()
            .map(|(index, agent)| {
                let pane = pane_id.clone();
                row(index, current == Some(agent))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(mark(Some(agent)).element(MARK, self.theme.foreground))
                            .child(agent.display_name()),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.toggle_chat_menu(&pane, Menu::Agent, window, cx);
                        this.choose_chat_agent(&pane, agent, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// Why the chat runs another agent than the one last used, or that the
    /// one it runs is short of plan room and another is not, offering to
    /// switch: a line over the composer of a chat that may switch. Why it
    /// started with another agent matters only until the first prompt.
    pub(in crate::chat::view) fn render_chat_agent_advice(
        &self,
        chat: &ChatPane,
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.config.chat.usage_suggestions {
            return None;
        }
        let (agents, current) = offered(chat.session.transcript(), self.chat_agents_allowed(chat))?;
        let current = current?;
        let rooms = self.chat_agent_rooms(&agents, std::time::SystemTime::now());
        let transcript = chat.session.transcript();
        // Trimming may drop every prompt of a long conversation, which a
        // truncated transcript still had.
        let fresh = !transcript.truncated
            && !transcript
                .entries
                .iter()
                .any(|entry| matches!(entry.kind, sheprd_chat_protocol::EntryKind::User { .. }));
        // The Agent button started this agent in place of the one last used.
        let launched = pick(&rooms, self.chats.last_started)?;
        let (reason, switch) = if fresh
            && launched.chosen == current
            && let Some((from, room)) = launched.instead_of
            && from != current
        {
            let why = short_text(from, &room)?;
            (
                fl!(
                    "chat-pick-started-instead",
                    agent = current.display_name(),
                    why = why
                ),
                None,
            )
        } else {
            // Compare against this chat's agent, even if another was used elsewhere.
            let pick = pick(&rooms, Some(current))?;
            let (_, room) = pick.instead_of?;
            (short_text(current, &room)?, Some(pick.chosen))
        };
        Some(
            div()
                .id("chat-agent-advice")
                .debug_selector(|| "chat-agent-advice".into())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .text_size(size)
                .text_color(rgb(self.theme.subtext()))
                .child(
                    div()
                        .debug_selector(|| "chat-agent-reason".into())
                        .child(reason),
                )
                .when_some(switch, |line, other| {
                    let pane = chat.target.pane_id.clone();
                    line.child(
                        self.chat_header_button("chat-agent-switch".into())
                            .child(fl!("chat-pick-switch", other = other.display_name()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.choose_chat_agent(&pane, other, cx);
                            })),
                    )
                })
                .child(
                    self.chat_header_button("chat-agent-disable-suggestions".into())
                        .child(fl!("chat-pick-disable"))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.disable_usage_suggestions(Config::save_preference, cx);
                        })),
                ),
        )
    }

    pub(in crate::chat) fn disable_usage_suggestions(
        &mut self,
        save: impl FnOnce(Preference) -> crate::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.config.chat.usage_suggestions {
            return;
        }
        self.config.chat.usage_suggestions = false;
        cx.notify();
        self.write_preference_with_rollback(
            move || save(Preference::ChatUsageSuggestions(false)),
            |this| this.config.chat.usage_suggestions = true,
            cx,
        );
    }

    /// Switches the chat in `pane_id` to `agent`, which the launcher then
    /// starts the next chat with too. While a turn runs, the chat switches
    /// once it ends, and the button shows `agent` for the next prompt;
    /// picking the running agent again cancels that. Every pick is sent,
    /// even one shown already: another client may have changed the
    /// scheduled switch since.
    pub(in crate::chat) fn choose_chat_agent(
        &mut self,
        pane_id: &str,
        agent: Agent,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        let transcript = pane.session.transcript();
        let current = transcript.harnesses.as_ref().and_then(|h| h.current);
        let turn = transcript
            .turn
            .filter(|_| transcript.status == Status::Working);
        if current == Some(agent) && turn.is_none() {
            return;
        }
        let target = pane.target.clone();
        self.chats.last_started = Some(agent);
        let command = Command::SwitchAgent {
            agent,
            model: None,
            when_idle: true,
        };
        let sent = self.chat_send_tracked(pane_id, &target, command, cx).ok();
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.pending_agent = turn
                .filter(|_| current != Some(agent))
                .zip(sent)
                .map(|(turn, id)| (agent, turn.started_ms, id));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
