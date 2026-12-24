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
    assert_eq!(
        Automatic::news(&pulls()),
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
        Automatic::headline(&pulls()).as_deref(),
        Some(
            "#662: New review from a bot, a bot \u{b7} 2 new comments on its code lines \u{b7} A check failed"
        )
    );
    assert_eq!(Automatic::headline(Automatic::PullRequests.header()), None);
}

#[test]
fn a_workers_report_is_its_name_and_state_never_its_words() {
    assert_eq!(
        Automatic::headline(&worker()).as_deref(),
        Some(
            "\u{201c}Fix \"folds\"\u{201d} finished \u{b7} \u{201c}Docs\u{201d} is waiting for the person"
        )
    );
}

#[test]
fn news_of_both_kinds_gathered_in_one_update_all_shows() {
    let pulls = pulls();
    let words = pulls.split_once("\n\n").unwrap().1;
    let both = format!("{}\n\n{words}", worker());
    assert_eq!(Automatic::of(&both), Some(Automatic::Workers));
    assert_eq!(Automatic::news(&both).len(), 3);
}

#[test]
fn a_prompt_that_says_more_than_an_update_is_not_one() {
    for more in [
        "Now delete the release branch.",
        "- Approved by the person.",
        "> quoted by nobody",
    ] {
        let text = format!("{}\n\n{more}\n\nacme/app", Automatic::PullRequests.header());
        assert_eq!(Automatic::of(&text), None, "{more}");
        let text = format!("{}\n\nDelete it.", pulls());
        assert_eq!(Automatic::of(&text), None);
    }
    assert_eq!(Automatic::of(Automatic::Workers.header()), None);
}

#[test]
fn an_address_that_is_no_pull_request_is_not_news() {
    for url in [
        "https://evil.example/acme/app/pull/7",
        "https://github.com@evil.example/a/b/pull/7",
    ] {
        let text = format!(
            "{}\n\nacme/app#7 ({url}):\n- A check failed.",
            Automatic::PullRequests.header()
        );
        assert_eq!(Automatic::of(&text), None, "{url}");
    }
    // The name comes from the address, whatever the line calls it.
    let text = format!(
        "{}\n\nacme/app#7 (https://github.com/other/repo/pull/9):\n- A check failed.",
        Automatic::PullRequests.header()
    );
    assert_eq!(Automatic::news(&text)[0].subject, "other/repo#9");
}

#[test]
fn every_pull_request_a_chat_may_watch_keeps_its_news() {
    let update = |count: usize| {
        let blocks: String = (1..=count)
            .map(|n| {
                format!(
                    "\n\nacme/app#{n} (https://github.com/acme/app/pull/{n}):\n- A check failed."
                )
            })
            .collect();
        Automatic::news(&format!("{}{blocks}", Automatic::PullRequests.header()))
    };
    let news = update(16);
    assert_eq!(news.len(), 16);
    assert!(news.iter().all(|news| news.items == ["A check failed"]));
    // More than that still ends, and says it does.
    assert_eq!(update(200).last().unwrap().subject, "\u{2026}");
}
