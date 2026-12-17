//! System notifications for Herdr 2 agents. herdr-core sends no
//! notifications, so the window posts one itself for each change its
//! attention service plays (`core_terminals::attention`): an agent that
//! needs the user, or one whose turn ended out of view. A finished turn
//! leads with its task; a chat that waits on the user shows its request,
//! with buttons that answer it (`answers`). A click shows its pane in
//! whichever window holds it.

use super::{
    Posted, Registry, Target,
    answers::{self, Pending},
    deliver,
};
use crate::SheprdWindow;
use crate::window::main_window::MainWindow;
use gpui::{App, Context, SharedString, SystemNotification};
use sheprd_backend::TerminalId;
use sheprd_notify::{News, text};
use std::time::Instant;

/// The app's own messages, for the text the daemon writes too.
pub(super) struct Messages;

impl text::Localize for Messages {
    fn message(&self, id: &str, args: &[(&str, &str)]) -> String {
        let args: Vec<(&str, crate::i18n::FluentValue<'_>)> = args
            .iter()
            .map(|(name, value)| (*name, crate::i18n::FluentValue::from(*value)))
            .collect();
        crate::i18n::message(id, &args)
    }
}

/// What a notification names: the agent, its terminal's title, where it
/// works, and what its chat waits on.
#[derive(Default)]
struct Details {
    agent: Option<String>,
    task: Option<String>,
    place: Option<String>,
    pending: Option<Pending>,
}

impl SheprdWindow {
    /// Posts a system notification about the agent in herdr-core terminal
    /// `terminal`, when notices go to the OS, the quiet hours allow it, and,
    /// for a finished turn, finished notices are on.
    /// A no-op without the registry, which only normal launches install.
    pub(crate) fn post_core_notification(
        &self,
        handle: MainWindow,
        terminal: &TerminalId,
        news: News,
        cx: &mut Context<Self>,
    ) {
        let config = self.config.notifications;
        if config.delivery() != crate::config::NotificationDelivery::System
            || config.quiet()
            || (news == News::Finished && !config.finished)
        {
            return;
        }
        if cx.try_global::<Registry>().is_none() {
            return;
        }
        // Any window may hear the change first; the details are the
        // window's that holds the agent.
        let details = self.core_agent_details(terminal, cx).or_else(|| {
            MainWindow::all(cx)
                .into_iter()
                .filter(|window| *window != handle)
                .find_map(|window| window.read(cx).ok()?.core_agent_details(terminal, cx))
        });
        let Details {
            agent,
            task,
            place,
            pending,
        } = details.unwrap_or_default();
        let agent = agent.unwrap_or_else(|| text::unnamed_agent(&Messages));
        let task = task.as_deref();
        // A request shows only on news that the agent needs the user.
        let pending = pending.filter(|_| news == News::NeedsYou);
        // The host leads the place line once there is another host to tell
        // this computer from.
        let host = (self.endpoints.len() > 1)
            .then(|| {
                self.endpoints
                    .iter()
                    .find(|endpoint| !endpoint.connection.target.is_remote())
                    .map(|endpoint| {
                        crate::notifications::safe_text(&endpoint.label, text::HOST_LIMIT)
                    })
            })
            .flatten();
        let place = text::hosted(host.as_deref(), place.as_deref());
        let text = text::compose(
            news,
            pending.as_ref().map(Pending::ask),
            &agent,
            task,
            place.as_deref(),
            &Messages,
        );
        let request = pending.and_then(|pending| pending.request);
        let tag = SharedString::from(text::tag(terminal));
        let notification = SystemNotification {
            tag: tag.clone(),
            title: text.title.into(),
            body: text.body.unwrap_or_default().into(),
            actions: request.as_ref().map(answers::actions).unwrap_or_default(),
        };
        cx.global_mut::<Registry>().record(Posted {
            tag,
            window: handle,
            target: Target::Core(terminal.clone()),
            request,
            at: Instant::now(),
            #[cfg(target_os = "linux")]
            bus_id: None,
        });
        deliver(notification, cx);
    }

    /// What a notification about `terminal`'s agent says of it, from this
    /// window, while it holds the agent.
    fn core_agent_details(&self, terminal: &TerminalId, cx: &App) -> Option<Details> {
        if !self.holds_core_agent(terminal, cx) {
            return None;
        }
        let info = self.core_agent_info(terminal, cx);
        let chat = self.core_chat_of(terminal);
        // The chat names the agent it runs now, which may not be the one
        // its command line started.
        let agent = chat
            .map(|pane| chat_agent_name(pane.session.agent()))
            .or_else(|| info.and_then(sheprd_core_client::agent_name));
        let pending = chat.and_then(|pane| {
            Pending::of(
                &pane.target.pane_id,
                &pane.target,
                pane.session.since().map(|cursor| cursor.epoch),
                pane.session.transcript(),
            )
        });
        Some(Details {
            agent,
            task: info.and_then(|info| info.title.clone()),
            place: self.core_agent_place(terminal, cx),
            pending,
        })
    }

    /// The chat this window holds in `terminal`, if it runs one.
    fn core_chat_of(&self, terminal: &TerminalId) -> Option<&crate::chat::chats::ChatPane> {
        let tab = self.core_terminals.tab_of(terminal)?;
        self.chats.pane(&self.core_chat_key(tab, terminal))
    }

    /// What the core last said of `terminal`: a pane of one of the window's
    /// tabs, or the shell shown in place of Herdr 1.
    fn core_agent_info<'a>(
        &'a self,
        terminal: &TerminalId,
        cx: &'a App,
    ) -> Option<&'a sheprd_backend::TerminalInfo> {
        self.core_terminals
            .chat_terminals()
            .find(|info| info.id == *terminal)
            .or_else(|| {
                let fallback = self.core_fallback_view()?;
                let shown = fallback.read(cx).terminal();
                (shown == terminal)
                    .then(|| {
                        self.core_terminals
                            .reported(&crate::core_terminals::Host::Local, shown)
                    })
                    .flatten()
            })
    }

    /// Where `terminal`'s agent works: its tab's workspace, and the tab's
    /// title when it has one.
    fn core_agent_place(&self, terminal: &TerminalId, cx: &App) -> Option<String> {
        let tab = self.core_terminals.tab_of(terminal)?;
        let shown = cx.try_global::<crate::browser::Store>()?.get(tab)?;
        let workspace = self
            .core_host()
            .map(|index| self.sessions(index))
            .and_then(|sessions| {
                sessions
                    .workspace(&shown.workspace_id)
                    .map(|workspace| workspace.label.clone())
            });
        text::place(workspace.as_deref(), Some(&shown.title))
    }

    /// Whether this window shows `terminal`, in a tab or as the shell shown
    /// in place of Herdr 1.
    /// Whether the window has listed this computer's agents yet.
    pub(super) fn heard_core_agents(&self) -> bool {
        self.core_terminals.core_listed()
    }

    pub(super) fn holds_core_agent(&self, terminal: &TerminalId, cx: &App) -> bool {
        self.core_terminals.tab_of(terminal).is_some()
            || self
                .core_fallback_view()
                .is_some_and(|view| view.read(cx).terminal() == terminal)
    }

    /// Shows the pane of `terminal`'s agent, as a click on its notification
    /// does. A settings page in front keeps the window as it is, as it does
    /// for a Herdr 1 notice.
    fn open_core_notification(
        &mut self,
        terminal: &TerminalId,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        window.activate_window();
        if self.menu.page.is_some() {
            return;
        }
        if let Some(tab) = self.core_terminals.tab_of(terminal) {
            self.open_core_overview_row(tab, terminal, window, cx);
        } else if let Some(view) = self.core_fallback_view() {
            window.focus(&view.read(cx).focus_handle().clone(), cx);
        }
    }
}

/// What a notification calls the agent a chat runs: its display name when
/// it is one Sheprd starts by name, else the name the chat gives, cleaned.
fn chat_agent_name(agent: &str) -> String {
    agent
        .parse::<sheprd_chat_protocol::Agent>()
        .map(|agent| agent.display_name().to_owned())
        .unwrap_or_else(|_| crate::notifications::safe_text(agent, 32))
}

/// Opens the agent a click on its notification names: in the window that
/// posted it while it still holds the agent, else in another that does.
/// Every window lists this computer's core, so the one that heard the
/// change first may not be the one that shows it.
pub(super) fn open(posted: MainWindow, terminal: &TerminalId, cx: &mut App) -> bool {
    let holds = |handle: &MainWindow, cx: &App| {
        handle
            .read(cx)
            .is_ok_and(|view| view.holds_core_agent(terminal, cx))
    };
    let target = std::iter::once(posted.clone())
        .chain(MainWindow::all(cx))
        .find(|handle| holds(handle, cx))
        .unwrap_or(posted);
    target
        .update(cx, |view, window, cx| {
            view.open_core_notification(terminal, window, cx);
        })
        .is_ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
