//! Backend identity follows the displayed pane and the workspace being inspected.
//! A tab's right-click menu names it; `[tab_labels] backend` also draws it in
//! the tab's corner, over its content.
use crate::{
    SheprdWindow,
    browser::{Location, Shown, Slot, Store, TabId, scope},
    i18n::fl,
};
use gpui::{prelude::*, *};
use sheprd_backend::{TerminalBackend, TerminalId};
use sheprd_chat_protocol::ChatService;
use sheprd_session::Keeper;

fn terminal_label(backend: TerminalBackend) -> String {
    match backend {
        TerminalBackend::Herdr => fl!("settings-tabs-backend-herdr"),
        TerminalBackend::Core => fl!("settings-tabs-backend-core"),
        TerminalBackend::Tmux => fl!("settings-tabs-backend-tmux"),
        TerminalBackend::Sheprd => fl!("settings-tabs-backend-sheprd"),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceBackend {
    Single(TerminalBackend),
    Mixed,
}

impl WorkspaceBackend {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Single(backend) => backend.name(),
            Self::Mixed => "mixed",
        }
    }

    pub(crate) const fn short_label(self) -> &'static str {
        match self {
            Self::Single(TerminalBackend::Herdr) => "H1",
            Self::Single(TerminalBackend::Core) => "H2",
            Self::Single(TerminalBackend::Tmux) => "tmux",
            Self::Single(TerminalBackend::Sheprd) => "sheprd",
            Self::Mixed => "mixed",
        }
    }

    pub(crate) fn label(self) -> String {
        match self {
            Self::Single(backend) => terminal_label(backend),
            Self::Mixed => fl!("worktree-popover-mixed"),
        }
    }
}

#[cfg(test)]
fn owners<'a>(mut terminals: impl Iterator<Item = &'a TerminalId>) -> Option<WorkspaceBackend> {
    let first = TerminalBackend::owner(terminals.next()?);
    Some(if terminals.any(|id| TerminalBackend::owner(id) != first) {
        WorkspaceBackend::Mixed
    } else {
        WorkspaceBackend::Single(first)
    })
}

impl SheprdWindow {
    pub(crate) fn workspace_backend(
        &self,
        index: usize,
        keeper: Keeper,
        id: &str,
        cx: &App,
    ) -> Option<WorkspaceBackend> {
        if keeper == Keeper::Herdr1 {
            return Some(WorkspaceBackend::Single(TerminalBackend::Herdr));
        }
        let (core, tmux, sheprd) = self.kept_workspace_terminal_counts(index, id, cx);
        match (core > 0, tmux > 0, sheprd > 0) {
            (false, false, false) => None,
            (true, false, false) => Some(WorkspaceBackend::Single(TerminalBackend::Core)),
            (false, true, false) => Some(WorkspaceBackend::Single(TerminalBackend::Tmux)),
            (false, false, true) => Some(WorkspaceBackend::Single(TerminalBackend::Sheprd)),
            _ => Some(WorkspaceBackend::Mixed),
        }
    }

    /// The single terminal backend of a workspace, or `None` when it has none
    /// or mixes backends.
    pub(crate) fn workspace_single_backend(
        &self,
        index: usize,
        keeper: Keeper,
        id: &str,
        cx: &App,
    ) -> Option<TerminalBackend> {
        match self.workspace_backend(index, keeper, id, cx)? {
            WorkspaceBackend::Single(backend) => Some(backend),
            WorkspaceBackend::Mixed => None,
        }
    }

    /// How many driven herdr-core, tmux, and Sheprd daemon terminals a kept workspace holds.
    pub(crate) fn kept_workspace_terminal_counts(
        &self,
        index: usize,
        id: &str,
        cx: &App,
    ) -> (usize, usize, usize) {
        let scope = scope(&self.endpoints[index]);
        let Some(store) = cx.try_global::<Store>() else {
            return (0, 0, 0);
        };
        let saved = store
            .in_workspace(&scope, id)
            .filter_map(|tab| match &tab.location {
                Some(Location::CoreTerminal { panes, observe, .. }) => {
                    let (panes, mirror) = self
                        .core_terminals
                        .tab_layout(tab.id)
                        .unwrap_or((panes, *observe));
                    (!mirror).then(|| panes.terminals())
                }
                _ => None,
            })
            .flatten();
        let fallback = (Some(index) == self.core_host() && id == sheprd_session::DEFAULT_WORKSPACE)
            .then(|| self.core_terminals.fallback_terminal())
            .flatten();
        let mut core = 0;
        let mut tmux = 0;
        let mut sheprd = 0;
        for terminal in saved.chain(fallback) {
            match TerminalBackend::owner(terminal) {
                TerminalBackend::Tmux => tmux += 1,
                TerminalBackend::Sheprd => sheprd += 1,
                TerminalBackend::Core | TerminalBackend::Herdr => core += 1,
            }
        }
        (core, tmux, sheprd)
    }

    fn pane_label(&self, backend: TerminalBackend, chat: Option<&str>) -> String {
        let chat = chat
            .filter(|key| self.chats.shown(key))
            .and_then(|key| self.chats.pane(key));
        match chat.and_then(|pane| pane.session.transcript().service) {
            Some(ChatService::T3Code) => "T3 Code".to_owned(), // i18n: product name
            _ => terminal_label(backend),
        }
    }

    /// What a Herdr 2 or tmux tab, or its menu, names: `terminal` when it is
    /// one of the tab's panes, else its focused pane.
    pub(crate) fn core_tab_backend(
        &self,
        id: TabId,
        terminal: Option<&TerminalId>,
        cx: &App,
    ) -> Option<String> {
        let tab = cx.try_global::<Store>()?.get(id)?;
        let Some(Location::CoreTerminal { panes, active, .. }) = &tab.location else {
            return None;
        };
        let terminal = terminal
            .filter(|id| panes.contains(id))
            .or_else(|| self.core_terminals.active_terminal(id))
            .or_else(|| active.as_ref().filter(|id| panes.contains(id)))
            .unwrap_or_else(|| panes.first());
        let chat = self
            .core_terminals
            .drives(id)
            .then(|| self.core_chat_key(id, terminal));
        Some(self.pane_label(TerminalBackend::owner(terminal), chat.as_deref()))
    }

    /// The backend line of a Herdr 1 tab's menu, from its focused pane when
    /// the tab holds it, which may be a T3 Code chat.
    pub(crate) fn herdr_menu_backend(&self, panes: &[String]) -> String {
        let pane = self
            .live
            .snapshot
            .as_ref()
            .and_then(|snap| snap.focused_pane_id.as_deref())
            .filter(|pane| panes.iter().any(|id| id == pane))
            .or_else(|| panes.first().map(String::as_str));
        self.pane_label(TerminalBackend::Herdr, pane)
    }

    /// A menu's last line: the backend, muted and inert, under the rows.
    pub(crate) fn render_menu_backend(&self, backend: String) -> Div {
        div()
            .debug_selector(|| "menu-backend".into())
            .mt(px(4.))
            .px(px(8.))
            .py(px(6.))
            .border_t_1()
            .border_color(rgb(self.theme.active))
            .text_color(rgb(self.theme.muted))
            .min_w_0()
            .truncate()
            .child(fl!("tab-menu-backend", backend = backend))
    }

    /// Keep native chat controls clear of the corner label without resizing
    /// the PTY on pane focus changes; nothing when the label is off.
    pub(crate) fn backend_label_height(&self) -> Pixels {
        if self.config.tab_labels.backend {
            px(self.config.ui.size * 0.85 * 1.5 + 8.)
        } else {
            px(0.)
        }
    }

    pub(super) fn with_backend_label(
        &self,
        body: AnyElement,
        shown: &Shown,
        slot: Slot,
        primary: bool,
        cx: &App,
    ) -> AnyElement {
        if !self.config.tab_labels.backend {
            return body;
        }
        let label = match shown {
            Shown::Page(id) => {
                let Some(label) = self.core_tab_backend(*id, None, cx) else {
                    return body;
                };
                label
            }
            Shown::Terminal if primary => {
                if let Some(terminal) = self.core_terminals.fallback_terminal() {
                    self.pane_label(TerminalBackend::owner(terminal), None)
                } else if self.focused_herdr_tab().is_some() {
                    let pane = self
                        .live
                        .snapshot
                        .as_ref()
                        .and_then(|snap| snap.focused_pane_id.as_deref());
                    self.pane_label(TerminalBackend::Herdr, pane)
                } else {
                    return body;
                }
            }
            Shown::Elsewhere(_) | Shown::Terminal => terminal_label(TerminalBackend::Herdr),
            Shown::Empty => return body,
        };
        let size = self.config.ui.size * 0.85;
        // Plain divs without mouse listeners or occlusion let pointer input reach the terminal.
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(body)
            .child(
                div()
                    .absolute()
                    .right(px(8.))
                    .bottom(px(4.))
                    .debug_selector(move || slot.selector("tab-backend"))
                    .rounded(px(3.))
                    .px(px(5.))
                    .bg(rgb(self.theme.background).opacity(0.84))
                    .text_size(px(size))
                    .line_height(px(size * 1.5))
                    .text_color(rgb(self.theme.muted))
                    .child(label),
            )
            .into_any_element()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{WorkspaceBackend, owners};
    use sheprd_backend::{TerminalBackend, TerminalId};

    #[test]
    fn workspace_backend_uses_its_actual_terminals() {
        let core = TerminalId::new("t1").unwrap();
        let tmux = TerminalId::new("tmux-00000000-0000-4000-8000-000000000001").unwrap();
        let sheprd = TerminalId::new("sheprd-0123456789abcdef").unwrap();
        assert_eq!(owners(std::iter::empty()), None);
        assert_eq!(
            owners([&core].into_iter()),
            Some(WorkspaceBackend::Single(TerminalBackend::Core))
        );
        assert_eq!(
            owners([&tmux, &tmux].into_iter()),
            Some(WorkspaceBackend::Single(TerminalBackend::Tmux))
        );
        assert_eq!(
            owners([&sheprd].into_iter()),
            Some(WorkspaceBackend::Single(TerminalBackend::Sheprd))
        );
        assert_eq!(
            owners([&tmux, &core].into_iter()),
            Some(WorkspaceBackend::Mixed)
        );
        assert_eq!(
            owners([&sheprd, &core].into_iter()),
            Some(WorkspaceBackend::Mixed)
        );
    }
}
