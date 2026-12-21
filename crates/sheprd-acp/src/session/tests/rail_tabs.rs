use super::*;

fn write(harness: &mut Harness, id: &str, source: &str) {
    harness.command(
        1,
        Command::WriteRailTab {
            id: id.to_owned(),
            title: format!("Tab {id}"),
            source: source.to_owned(),
        },
    );
}

/// Sends `text` and returns the prompt's request id and its text blocks.
fn ask(harness: &mut Harness, text: &str) -> (i64, String) {
    harness.command(
        1,
        Command::Prompt {
            origin: None,
            text: text.to_owned(),
            attachments: Vec::new(),
        },
    );
    let request = harness.last_request("session/prompt");
    let blocks = request["params"]["prompt"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let told = blocks
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (request["id"].as_i64().unwrap_or_default(), told)
}

#[test]
fn writes_version_tabs_and_closing_tells_the_agent_once() {
    let mut harness = ready();
    let turn = prompt(&mut harness, 1, "bench it");
    write(&mut harness, "bench", "one");
    write(&mut harness, "bench", "two");
    let tabs = &harness.transcript().rail_tabs;
    assert_eq!(tabs.open.len(), 1);
    assert_eq!(
        (tabs.open[0].source.as_str(), tabs.open[0].version),
        ("two", 2)
    );
    harness.respond(turn, json!({"stopReason": "end_turn"}));

    harness.command(1, Command::SetRailTabs { on: true });
    harness.command(
        1,
        Command::CloseRailTab {
            id: "bench".to_owned(),
        },
    );
    let tabs = &harness.transcript().rail_tabs;
    assert!(!tabs.on, "closing the last tab turned the tabs off");
    assert_eq!(tabs.closed[0].id, "bench");

    let (turn, note) = ask(&mut harness, "thanks");
    assert!(note.contains("turned the right pane's tabs off"), "{note}");
    assert!(note.contains("closed: `bench` (Tab bench)"), "{note}");
    harness.respond(turn, json!({"stopReason": "end_turn"}));

    let (_, note) = ask(&mut harness, "and now");
    assert!(
        !note.contains("right pane"),
        "an unchanged state is not said again"
    );
}

#[test]
fn a_write_to_a_closed_tab_keeps_it_closed_until_reopened() {
    let mut harness = ready();
    write(&mut harness, "logo", "one");
    harness.command(
        1,
        Command::CloseRailTab {
            id: "logo".to_owned(),
        },
    );
    write(&mut harness, "logo", "two");
    let tabs = &harness.transcript().rail_tabs;
    assert!(tabs.open.is_empty());
    assert_eq!(tabs.closed[0].source, "two");
    harness.command(
        1,
        Command::ReopenRailTab {
            id: "logo".to_owned(),
        },
    );
    let tabs = &harness.transcript().rail_tabs;
    assert!(tabs.on);
    assert_eq!(tabs.open[0].version, 2);
}

#[test]
fn a_tab_that_does_not_fit_is_refused() {
    let mut harness = ready();
    harness.command(
        1,
        Command::WriteRailTab {
            id: "a b".to_owned(),
            title: "Bad".to_owned(),
            source: "x".to_owned(),
        },
    );
    assert!(harness.transcript().rail_tabs.open.is_empty());
}
