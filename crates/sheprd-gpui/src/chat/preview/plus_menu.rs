//! Synthetic commands, skills, and text shortcuts for capturing the composer `+` menu.

use crate::SheprdWindow;
use crate::chat::shortcuts::Category;
use gpui::{App, Context, Window};
use sheprd_chat_protocol::{SlashCommand, Status, Transcript};
use sheprd_remote_control::control::shortcuts::{TextShortcut, TextShortcuts};

pub(super) fn apply(transcript: &mut Transcript, cx: &mut App) {
    transcript.status = Status::Idle;
    transcript.commands = vec![
        SlashCommand {
            name: "goal".into(),
            description: "Run until the specified goal is completely finished".into(), // i18n: data
            hint: Some("<goal>".into()),
        },
        SlashCommand {
            name: "compact".into(),
            description: "Compact the conversation now (summarize history)".into(), // i18n: data
            hint: None,
        },
        SlashCommand {
            name: "review".into(),
            description: "Review the current branch diff for regressions".into(), // i18n: data
            hint: None,
        },
        SlashCommand {
            name: "plan".into(),
            description: "Outline a step-by-step plan before editing".into(), // i18n: data
            hint: None,
        },
        SlashCommand {
            name: "skill:code-audit".into(),
            description: "Audit changed files for subtle bugs".into(), // i18n: data
            hint: Some("[scope]".into()),
        },
        SlashCommand {
            name: "skill:release-notes".into(),
            description: "Draft changelog notes from recent commits".into(), // i18n: data
            hint: None,
        },
    ];
    let shortcut = |id: &str, title: &str, text: &str, uses, pinned| TextShortcut {
        id: id.into(),
        title: title.into(),
        text: text.into(),
        uses,
        pinned,
    };
    crate::text_shortcuts::Store::hold(
        cx,
        TextShortcuts::new(
            [
                shortcut(
                    "sheprd-default-review-agent",
                    "Review agent", // i18n: data
                    "Create a Sheprd tab and trigger a new ACP agent I can steer, sending a prompt to read and follow review.md from Sheprd's prompts folder ($XDG_CONFIG_HOME/sheprd/prompts, ~/.config/sheprd/prompts, or %APPDATA%\\sheprd\\prompts on Windows) to review the code produced so far in this worktree.", // i18n: data
                    18,
                    true,
                ),
                shortcut(
                    "sheprd-default-security-review",
                    "Security review", // i18n: data
                    "Create a Sheprd tab and trigger a new ACP agent I can steer, sending a prompt to read and follow security-review.md from Sheprd's prompts folder ($XDG_CONFIG_HOME/sheprd/prompts, ~/.config/sheprd/prompts, or %APPDATA%\\sheprd\\prompts on Windows) to review the code produced so far in this worktree.", // i18n: data
                    12,
                    false,
                ),
                shortcut(
                    "commit",
                    "Commit",                                       // i18n: data
                    "Commit, push and create a PR if not existing", // i18n: data
                    9,
                    false,
                ),
                shortcut(
                    "proceed",
                    "Proceed",                                   // i18n: data
                    "Proceed with anything that is left to do.", // i18n: data
                    6,
                    false,
                ),
                shortcut(
                    "fix-ci",
                    "Fix CI", // i18n: data
                    "Check the failing CI jobs, fix the root cause, and re-run.", // i18n: data
                    4,
                    false,
                ),
            ],
            1,
        ),
    );
}

pub(super) fn open(
    view: &mut SheprdWindow,
    pane_id: &str,
    case: &str,
    window: &mut Window,
    cx: &mut Context<SheprdWindow>,
) {
    view.toggle_chat_shortcuts(pane_id, window, cx);
    if let Some(pane) = view.chats.pane_mut(pane_id) {
        pane.shortcuts.set(true, crate::motion::now(), true);
        if case == "plus-menu" {
            pane.palette.root_selected = Some(crate::chat::shortcuts::RootItem::Shortcut(0));
        }
    }
    let category = match case {
        "plus-menu-commands" => Some(Category::Commands),
        _ => None,
    };
    if let Some(category) = category {
        view.browse_chat_category(pane_id, Some(category), window, cx);
    }
}
