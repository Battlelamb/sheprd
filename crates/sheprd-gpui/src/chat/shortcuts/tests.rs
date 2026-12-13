use super::*;
use core::prelude::v1::test;

fn shortcut(id: &str, title: &str, text: &str) -> TextShortcut {
    TextShortcut {
        id: id.into(),
        title: title.into(),
        text: text.into(),
        uses: 0,
        pinned: false,
    }
}

fn transcript(commands: &[&str]) -> Transcript {
    let mut transcript = Transcript::new("Claude");
    transcript.commands = commands
        .iter()
        .map(|name| SlashCommand {
            name: (*name).into(),
            description: String::new(),
            hint: None,
        })
        .collect();
    transcript
}

#[test]
fn a_slash_lists_shortcuts_before_the_agents_commands() {
    let shortcuts = [
        shortcut("a", "Carry on", "Please continue"),
        shortcut("b", "Review", "Review the diff"),
    ];
    let transcript = transcript(&["review", "compact"]);
    let found = completions(&shortcuts, &transcript, "/", false);
    assert_eq!(
        found,
        [
            Completion::Shortcut(&shortcuts[0]),
            Completion::Shortcut(&shortcuts[1]),
            Completion::Command(&transcript.commands[0]),
            Completion::Command(&transcript.commands[1]),
            Completion::Suggestions,
        ]
    );
    let found = completions(&shortcuts, &transcript, "/rev", false);
    assert_eq!(
        found,
        [
            Completion::Shortcut(&shortcuts[1]),
            Completion::Command(&transcript.commands[0]),
        ]
    );
    // The query matches a shortcut's text as well as its label.
    let found = completions(&shortcuts, &transcript, "/continue", false);
    assert_eq!(found, [Completion::Shortcut(&shortcuts[0])]);
}

#[test]
fn only_a_lone_slash_word_opens_the_list() {
    let shortcuts = [shortcut("a", "Carry on", "Please continue")];
    let transcript = transcript(&["review"]);
    assert!(completions(&shortcuts, &transcript, "", false).is_empty());
    assert!(completions(&shortcuts, &transcript, "carry", false).is_empty());
    assert!(completions(&shortcuts, &transcript, "/carry on", false).is_empty());
}

#[test]
fn the_slash_list_shows_a_bounded_number_of_shortcuts() {
    let shortcuts: Vec<_> = (0..SLASH_SHORTCUTS + 4)
        .map(|index| shortcut(&format!("s{index}"), "", "text"))
        .collect();
    let transcript = transcript(&[]);
    assert_eq!(
        completions(&shortcuts, &transcript, "/", false)
            .iter()
            .filter(|row| matches!(row, Completion::Shortcut(_)))
            .count(),
        SLASH_SHORTCUTS
    );
}

#[test]
fn the_popover_finds_shortcuts_in_order() {
    let shortcuts = [
        shortcut("a", "Carry on", "Please continue"),
        shortcut("b", "", "Review the diff"),
        shortcut("c", "Explain", "Explain what you changed"),
    ];
    let ids = |query| {
        found(&shortcuts, query)
            .map(|shortcut| shortcut.id.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(""), ["a", "b", "c"]);
    assert_eq!(ids("e"), ["a", "b", "c"]);
    assert_eq!(ids("CHANGED"), ["c"]);
    assert!(ids("nothing").is_empty());
}

#[test]
fn a_shortcut_sends_alone_or_joins_the_draft() {
    assert_eq!(applied("", true, "carry on"), ("carry on".into(), true));
    assert_eq!(applied("  ", true, "carry on"), ("carry on".into(), true));
    // Files waiting to go keep it in the draft, as on the phone.
    assert_eq!(applied("", false, "carry on"), ("carry on".into(), false));
    assert_eq!(
        applied("look at", true, "carry on"),
        ("look at carry on".into(), false)
    );
}

#[test]
fn resume_comes_after_the_agents_commands_and_replaces_its_own() {
    let transcript = transcript(&["review", "resume", "clear"]);
    // Tab on `/re` still completes the agent's first command.
    assert_eq!(
        completions(&[], &transcript, "/re", true),
        [
            Completion::Command(&transcript.commands[0]),
            Completion::Resume
        ]
    );
    assert_eq!(
        completions(&[], &transcript, "/res", true),
        [Completion::Resume]
    );
    // Where no session can be resumed, the agent's own `/resume` stays.
    assert_eq!(
        completions(&[], &transcript, "/res", false),
        [Completion::Command(&transcript.commands[1])]
    );
    assert!(
        completions(&[], &transcript, "/cl", true)
            .iter()
            .all(|row| *row != Completion::Resume)
    );
}

#[test]
fn the_reserved_issue_prompt_is_never_offered() {
    use sheprd_remote_control::control::shortcuts::ISSUE_PROMPT_ID;
    let shortcuts = [
        shortcut(ISSUE_PROMPT_ID, "Issue worktree prompt", "Work on {url}"),
        shortcut("a", "Carry on", "Please continue"),
    ];
    let transcript = transcript(&[]);
    assert_eq!(
        completions(&shortcuts, &transcript, "/", false),
        [Completion::Shortcut(&shortcuts[1]), Completion::Suggestions]
    );
    assert!(completions(&shortcuts, &transcript, "/issue", false).is_empty());
    let ids: Vec<_> = found(&shortcuts, "").map(|own| own.id.as_str()).collect();
    assert_eq!(ids, ["a"]);
    assert_eq!(found(&shortcuts, "worktree").count(), 0);
}

#[test]
fn suggestions_opens_locally_even_with_a_matching_command_or_shortcut() {
    let shortcuts = [shortcut("a", "Review", "Review my suggestions")];
    let transcript = transcript(&["suggestions"]);
    assert_eq!(
        completions(&[], &transcript, "/sug", false),
        [Completion::Suggestions]
    );
    assert_eq!(
        completions(&shortcuts, &transcript, "/suggestions", false),
        [Completion::Suggestions]
    );
    assert!(completions(&[], &transcript, "/suggestions extra", true).is_empty());
}
