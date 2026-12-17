//! The menus a chat opens over its header and composer.

/// The menu open over a chat's header.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Menu {
    /// The agents the chat may still switch to.
    Agent,
    HomeHosts,
    HomeModes,
    /// The agent's older list of session modes.
    Modes,
    /// The choices of one setting, by id.
    Setting(String),
    /// Every setting the header has no button for.
    Settings,
    /// The person's text shortcuts, from the composer's button.
    Shortcuts,
    /// Unsent drafts across all chats, from the composer's drafts button.
    Drafts,
    /// The automations that can run on this chat's pull request.
    Automations,
    /// Earlier sessions of the chat's project, from `/resume`.
    Resume,
    /// Previous suggestions from this chat, collected when the picker opens.
    Suggestions(std::rc::Rc<[super::super::next_steps::Suggestion]>),
}
