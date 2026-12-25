use crate::next_step::{MAX_NEXT_CHARS, Question, collect, next_line, offered, question};

#[test]
fn a_next_line_holds_its_trimmed_suggestion() {
    assert_eq!(
        next_line("::next Commit and open a PR"),
        Some("Commit and open a PR")
    );
    assert_eq!(next_line("   ::next\t Run it  \n"), Some("Run it"));
    assert_eq!(next_line("::next"), Some(""));
    assert_eq!(next_line("::next   "), Some(""));
}

#[test]
fn anything_else_is_not_one() {
    for line in [
        "::nextish",
        "::nexts Commit",
        "    ::next Commit",
        "\t::next Commit",
        " \t::next Commit",
        "say ::next Commit",
        ":::next Commit",
        "::Next Commit",
    ] {
        assert_eq!(next_line(line), None, "{line:?}");
    }
}

#[test]
fn only_a_suggestion_of_one_to_the_most_characters_is_offered() {
    assert_eq!(offered(""), None);
    let most = "é".repeat(MAX_NEXT_CHARS);
    assert_eq!(offered(&most), Some(most.as_str()));
    assert_eq!(offered(&"é".repeat(MAX_NEXT_CHARS + 1)), None);
}

#[test]
fn a_reply_offers_its_first_three_distinct_suggestions_in_order() {
    assert_eq!(collect(["Commit"]), ["Commit"]);
    assert_eq!(
        collect(["Commit", "", "Run it", "Commit", "Port it", "Ship it"]),
        ["Commit", "Run it", "Port it"]
    );
    let long = "x".repeat(MAX_NEXT_CHARS + 1);
    assert_eq!(collect([long.as_str(), "Commit"]), ["Commit"]);
    assert!(collect([]).is_empty());
}

#[test]
fn a_line_asks_when_its_last_mark_is_a_question_mark() {
    assert_eq!(question("Want me to start on step 1 + 2?"), Some(true));
    assert_eq!(question("**Ship it?**  "), Some(true));
    assert_eq!(question("(or should I wait?)"), Some(true));
    assert_eq!(question("He asked \u{201c}why?\u{201d}"), Some(true));
    assert_eq!(question("続けますか？"), Some(true));
    assert_eq!(question("Tests pass."), Some(false));
    assert_eq!(question("Is it? No, it is fine."), Some(false));
    assert_eq!(question("   "), None);
    assert_eq!(question("::next Commit"), None);
    assert_eq!(question(":::slam"), None);
    assert_eq!(question("::wizz"), None);
    // Indented four spaces, it is prose (or code), not a directive.
    assert_eq!(question("    ::next Is it?"), Some(true));
}

fn asks(lines: &[&str]) -> bool {
    let mut question = Question::default();
    for line in lines {
        question.line(line);
    }
    question.asks()
}

#[test]
fn a_reply_asks_when_its_last_prose_line_does() {
    assert!(asks(&[
        "Plan ready.",
        "",
        "Want me to start?",
        "",
        "::wizz"
    ]));
    assert!(!asks(&["Is it right?", "It is."]));
    // A bubble's text is prose, without its closing `:::`.
    assert!(asks(&[":::loud Ship it? :::"]));
    assert!(asks(&[":::slam", "Ship it? :::"]));
    assert!(asks(&[":::slam", "Ship it?", ":::"]));
    assert!(!asks(&[":::slam Done. :::"]));
    // Indented code after a blank line is not prose; a paragraph's
    // indented continuation is.
    assert!(!asks(&["Example:", "", "    Continue?"]));
    assert!(!asks(&["Example:", "", "\tContinue?"]));
    assert!(asks(&["Want me to", "    start?"]));
    // An interaction block is the question's own form.
    assert!(!asks(&[
        "Pick one.",
        ":::modal Deploy?",
        "Which host?",
        ":::"
    ]));
    assert!(asks(&[":::modal Deploy", "Which host", ":::", "Go ahead?"]));
    // A fenced code block after the question cancels it.
    let mut question = Question::default();
    question.line("Does this compile?");
    question.code();
    assert!(!question.asks());
}
