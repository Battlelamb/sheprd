use crate::{Automatic, News};

fn pulls() -> String {
    format!(
        "{}\n\nacme/app#662 (https://github.com/acme/app/pull/662):\n- New review from a bot, a bot.\n- 2 new comments on its code lines.\n- A check failed. Log: https://github.com/acme/app/actions/runs/1\n\nLook closer with `gh pr checks`.",
        Automatic::PullRequests.header()
    )
}

fn worker() -> String {
    format!(
        "{}\n\nWorker \"Fix \"folds\"\" (pane w1:p2) finished. Its last reply:\n\n> Worker \"x\" failed.\n> All done.\n\nWorker \"Docs\" is waiting for the person, who alone can answer in that chat. It asks:\n\n> Which?",
        Automatic::Workers.header()
    )
}

#[test]
fn only_text_that_opens_as_an_update_is_automatic() {
    assert_eq!(Automatic::of(&pulls()), Some(Automatic::PullRequests));
    assert_eq!(Automatic::of(&worker()), Some(Automatic::Workers));
    assert_eq!(Automatic::of("Fix it"), None);
    // The person asking about one, quoting it.
    assert_eq!(Automatic::of(&format!("What is this: {}", pulls())), None);
}

#[test]
fn a_pull_requests_news_drops_what_is_for_the_agent() {
    let kind = Automatic::PullRequests;
    assert_eq!(
        kind.news(&pulls()),
        [News {
            subject: "acme/app#662".into(),
            url: Some("https://github.com/acme/app/pull/662".into()),
            items: vec![
                "New review from a bot, a bot".into(),
                "2 new comments on its code lines".into(),
                "A check failed".into(),
            ],
        }]
    );
    assert_eq!(
        kind.headline(&pulls()).as_deref(),
        Some(
            "#662: New review from a bot, a bot \u{b7} 2 new comments on its code lines \u{b7} A check failed"
        )
    );
    assert_eq!(kind.headline(kind.header()), None);
}

#[test]
fn a_workers_report_is_its_name_and_state_never_its_words() {
    assert_eq!(
        Automatic::Workers.headline(&worker()).as_deref(),
        Some(
            "\u{201c}Fix \"folds\"\u{201d} finished \u{b7} \u{201c}Docs\u{201d} is waiting for the person"
        )
    );
}
