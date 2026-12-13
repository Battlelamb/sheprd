use super::*;
use crate::naming::{
    AUTO_RENAME_MAX_ROUND_TRIPS, AUTO_RENAME_MIN_ROUND_TRIPS, Answer, MARK, MAX_CHARS,
    SPACE_PROMPT, SpaceName, Subject, answer, ask_prompt, completed_round_trips, marked,
    render_space_prompt, space_title_from, terminal_answer, title_from,
};

fn entry(id: u64, kind: EntryKind) -> Entry {
    Entry {
        id: EntryId(id),
        kind,
    }
}

fn user(id: u64, text: &str) -> Entry {
    entry(
        id,
        EntryKind::User {
            guest: None,
            text: text.into(),
            files: 0,
            note: None,
        },
    )
}

fn agent(id: u64, text: &str) -> Entry {
    entry(id, EntryKind::Agent { text: text.into() })
}

fn turn(id: u64, end: TurnEnd) -> Entry {
    entry(
        id,
        EntryKind::Turn(TurnSummary {
            patch: None,
            duration_ms: 1,
            ended_ms: None,
            end,
            tokens: None,
        }),
    )
}

#[test]
fn a_plain_title_is_kept() {
    assert_eq!(
        title_from("Fix login redirect").as_deref(),
        Some("Fix login redirect")
    );
}

#[test]
fn quotes_labels_emphasis_and_a_final_period_are_dropped() {
    assert_eq!(
        title_from("\"Fix login redirect.\"").as_deref(),
        Some("Fix login redirect")
    );
    assert_eq!(
        title_from("**Title:** Relay setup").as_deref(),
        Some("Relay setup")
    );
    assert_eq!(title_from("“Tab titles”").as_deref(), Some("Tab titles"));
    assert_eq!(
        title_from("NAME: Push relay").as_deref(),
        Some("Push relay")
    );
}

#[test]
fn a_long_answer_is_cut_on_a_word() {
    let title =
        title_from("Rework the phone session sheet so agents can name every chat tab").unwrap();
    assert!(title.chars().count() <= MAX_CHARS);
    assert_eq!(title, "Rework the phone session sheet so agents");
}

#[test]
fn one_long_word_is_cut_to_the_limit() {
    let title = title_from(&"x".repeat(100)).unwrap();
    assert_eq!(title.chars().count(), MAX_CHARS);
}

#[test]
fn an_empty_answer_has_no_title() {
    assert_eq!(title_from("  \"\" . "), None);
}

#[test]
fn the_prompt_never_holds_the_mark_its_answer_starts_with() {
    for subject in [Subject::Tab, Subject::Workspace] {
        let prompt = ask_prompt(subject, "NAME: sneaky", 7);
        assert!(!prompt.contains(MARK), "{prompt}");
        assert!(marked(&prompt).is_empty());
    }
    assert!(ask_prompt(Subject::Workspace, "x", 7).contains("this workspace"));
    assert!(ask_prompt(Subject::Tab, "x", 7).contains("this tab"));
}

#[test]
fn a_chat_answers_once_its_turn_ends_well() {
    let prompt = ask_prompt(Subject::Workspace, "herdr", 7);
    let mut chat = Transcript::new("Claude");
    chat.entries = vec![user(1, "earlier"), agent(2, "done"), turn(3, TurnEnd::Done)];
    assert_eq!(answer(&prompt, &chat, None), None, "not asked yet");
    chat.entries.push(user(4, &prompt));
    chat.entries.push(agent(5, "NAME: Push "));
    assert_eq!(answer(&prompt, &chat, None), None, "still answering");
    chat.entries.push(agent(6, "relay\nmore words"));
    chat.entries.push(turn(7, TurnEnd::Done));
    assert_eq!(
        answer(&prompt, &chat, None),
        Some(Answer::Name("Push relay".into()))
    );
}

#[test]
fn a_stopped_or_empty_turn_gives_no_name() {
    let prompt = ask_prompt(Subject::Tab, "1", 7);
    let mut chat = Transcript::new("Claude");
    chat.entries = vec![
        user(1, &prompt),
        agent(2, "NAME: x"),
        turn(3, TurnEnd::Cancelled),
    ];
    assert_eq!(answer(&prompt, &chat, None), Some(Answer::NoName));
    chat.entries = vec![user(1, &prompt), agent(2, " \"\" "), turn(3, TurnEnd::Done)];
    assert_eq!(answer(&prompt, &chat, None), Some(Answer::NoName));
}

#[test]
fn only_a_prompt_after_the_last_entry_seen_counts() {
    let prompt = ask_prompt(Subject::Tab, "1", 7);
    let mut chat = Transcript::new("Claude");
    chat.entries = vec![
        user(1, &prompt),
        agent(2, "NAME: Old"),
        turn(3, TurnEnd::Done),
    ];
    assert_eq!(answer(&prompt, &chat, Some(EntryId(3))), None);
    chat.entries.push(user(4, &prompt));
    chat.entries.push(agent(5, "NAME: New one"));
    chat.entries.push(turn(6, TurnEnd::Done));
    assert_eq!(
        answer(&prompt, &chat, Some(EntryId(3))),
        Some(Answer::Name("New one".into()))
    );
}

#[test]
fn a_terminal_answer_is_found_past_bullets_and_box_edges() {
    let screen = "> Suggest a short name\n⏺ NAME: Relay metrics\n│ NAME: Push relay │\nNAME:\n";
    assert_eq!(marked(screen), ["Relay metrics", "Push relay"]);
    assert!(marked("the word NAME in capitals, a colon").is_empty());
}

#[test]
fn a_terminal_answer_follows_its_own_request() {
    let first = ask_prompt(Subject::Tab, "1", 41);
    let screen = format!("> {first}\n⏺ NAME: Old name\n");
    assert_eq!(terminal_answer(&screen, 41).as_deref(), Some("Old name"));
    // Asked again: the earlier answer is not this request's.
    let second = ask_prompt(Subject::Tab, "Old name", 42);
    let asked = format!("{screen}> {second}\n");
    assert_eq!(terminal_answer(&asked, 42), None);
    let answered = format!("{asked}⏺ NAME: New name\n");
    assert_eq!(terminal_answer(&answered, 42).as_deref(), Some("New name"));
    assert_eq!(terminal_answer(&answered, 43), None);
}

#[test]
fn generated_workspace_names_match_placeholders_only() {
    for name in [
        "green-meadow-a5eb",
        "worktree-green-forest-0c5b",
        "worktree/calm-river-0042",
        "sheprd/calm-river-0042",
    ] {
        assert!(crate::naming::generated_workspace(name), "{name}");
    }
    for name in [
        "herdr-gpui",
        "Green-Meadow-a5eb",
        "feat/ios-push",
        "fix-tabs",
        "green-meadow-123g",
        "",
    ] {
        assert!(!crate::naming::generated_workspace(name), "{name}");
    }
}

#[test]
fn prompt_label_strips_controls_and_cuts_to_max_chars() {
    assert_eq!(
        crate::naming::prompt_label("fix \u{1b}]0;evil\u{7}\n  spaces").as_deref(),
        Some("fix ]0;evil spaces")
    );
    assert_eq!(crate::naming::prompt_label("  \n\t "), None);
    let long = crate::naming::prompt_label(&"word ".repeat(20)).unwrap();
    assert!(long.chars().count() <= MAX_CHARS);
    assert!(long.ends_with('\u{2026}'));
}

#[test]
fn space_prompt_fills_context_once_and_preserves_unknown_placeholders() {
    assert!(SPACE_PROMPT.contains("{{ context }}"));
    let rendered = render_space_prompt(
        "Name in 4 words ({{ other }}): {{ context }}",
        "Person: fix {{ context }} bug",
    );
    assert_eq!(
        rendered,
        "Name in 4 words ({{ other }}): Person: fix {{ context }} bug"
    );
    assert_eq!(
        render_space_prompt("Name: {{context}}", "hello"),
        "Name: hello"
    );
    assert_eq!(
        render_space_prompt("Give me a short name.", "Person: hi"),
        "Give me a short name.\n\nPerson: hi"
    );
    assert_eq!(render_space_prompt("Name: {{ context }}", ""), "Name: ");
}

#[test]
fn space_title_from_recognizes_none_as_not_enough_context() {
    assert_eq!(space_title_from("NONE"), SpaceName::NotEnoughContext);
    assert_eq!(space_title_from("\"none\"."), SpaceName::NotEnoughContext);
    assert_eq!(
        space_title_from("**Name:** None"),
        SpaceName::NotEnoughContext
    );
    assert_eq!(space_title_from("  \"\" . "), SpaceName::Empty);
    assert_eq!(
        space_title_from("Fix OAuth redirect"),
        SpaceName::Name("Fix OAuth redirect".into())
    );
}

#[test]
fn completed_round_trips_counts_only_finished_exchanges() {
    let mut chat = Transcript::new("Claude");
    chat.status = Status::Working;
    assert_eq!(completed_round_trips(&chat), 0);

    // In-flight first turn does not count yet.
    chat.entries = vec![user(1, "one"), agent(2, "working")];
    assert_eq!(completed_round_trips(&chat), 0);

    // Turn 1 done.
    chat.entries.push(turn(3, TurnEnd::Done));
    chat.status = Status::Idle;
    assert_eq!(completed_round_trips(&chat), AUTO_RENAME_MIN_ROUND_TRIPS);

    // Cancelled turn does not count.
    chat.entries.push(user(4, "abort"));
    chat.entries.push(agent(5, "partial"));
    chat.entries.push(turn(6, TurnEnd::Cancelled));
    assert_eq!(completed_round_trips(&chat), 1);

    // Turns 2 and 3 done.
    chat.entries.push(user(7, "two"));
    chat.entries.push(turn(8, TurnEnd::Done));
    chat.entries.push(user(9, "three"));
    chat.entries.push(agent(10, "done"));
    chat.entries.push(turn(11, TurnEnd::Done));
    assert_eq!(completed_round_trips(&chat), AUTO_RENAME_MAX_ROUND_TRIPS);

    // Observed transcript without Turn summaries counts completed pairs when idle.
    let mut observed = Transcript::new("Codex");
    observed.status = Status::Working;
    observed.entries = vec![
        user(1, "a"),
        agent(2, "b"),
        user(3, "c"),
        agent(4, "d"),
        user(5, "e"),
        agent(6, "f"),
    ];
    assert_eq!(completed_round_trips(&observed), 2);
    observed.status = Status::Idle;
    assert_eq!(completed_round_trips(&observed), 3);
}
