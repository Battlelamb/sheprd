use super::*;
use sheprd_chat_protocol::rail_tab;

/// A ready chat keeping tab files in a fresh folder.
fn with_tabs() -> (Harness, tempfile::TempDir) {
    let dir = tempfile::Builder::new()
        .prefix("tabs")
        .tempdir()
        .expect("a temporary folder");
    let mut harness = ready();
    harness.session.keep_rail_tabs(dir.path().to_owned());
    (harness, dir)
}

/// Writes tab `id`'s file as the agent does, then publishes it.
fn write(harness: &mut Harness, dir: &tempfile::TempDir, id: &str, source: &str) {
    std::fs::write(rail_tab::file(dir.path(), id), source).expect("the tab file");
    harness.command(
        1,
        Command::WriteRailTab {
            id: id.to_owned(),
            title: format!("Tab {id}"),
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
fn a_tab_is_its_file_and_each_change_is_a_kept_version() {
    let (mut harness, dir) = with_tabs();
    write(&mut harness, &dir, "bench", "one");
    write(&mut harness, &dir, "bench", "one");
    assert_eq!(
        harness.transcript().rail_tabs.open[0].version,
        1,
        "unchanged"
    );
    write(&mut harness, &dir, "bench", "two");
    let tab = harness.transcript().rail_tabs.open[0].clone();
    assert_eq!(tab.version, 2);
    assert_eq!(tab.hash, sheprd_chat_protocol::sha256_hex(b"two"));
    let json = serde_json::to_string(harness.transcript()).unwrap_or_default();
    assert!(!json.contains("\"two\""), "the transcript holds no source");
    for (version, source) in [(1, "one"), (2, "two")] {
        let kept = std::fs::read_to_string(rail_tab::version_file(dir.path(), "bench", version));
        assert_eq!(kept.ok().as_deref(), Some(source));
    }
}

#[test]
fn old_versions_are_removed() {
    let (mut harness, dir) = with_tabs();
    for version in 1..=rail_tab::MAX_VERSIONS + 1 {
        write(&mut harness, &dir, "bench", &format!("v{version}"));
    }
    assert!(!rail_tab::version_file(dir.path(), "bench", 1).exists());
    assert!(rail_tab::version_file(dir.path(), "bench", 2).exists());
}

#[test]
fn a_tab_without_its_file_is_refused() {
    let (mut harness, _dir) = with_tabs();
    harness.command(
        1,
        Command::WriteRailTab {
            id: "bench".to_owned(),
            title: "Bench".to_owned(),
        },
    );
    assert!(harness.transcript().rail_tabs.open.is_empty());
}

#[test]
fn closing_tells_the_agent_once_and_names_the_files() {
    let (mut harness, dir) = with_tabs();
    write(&mut harness, &dir, "bench", "one");
    write(&mut harness, &dir, "logo", "two");
    harness.command(1, Command::SetRailTabs { on: true });
    harness.command(
        1,
        Command::CloseRailTab {
            id: "logo".to_owned(),
        },
    );
    let (turn, note) = ask(&mut harness, "thanks");
    assert!(note.contains("pressed +"), "{note}");
    assert!(note.contains("ID.luau"), "{note}");
    assert!(note.contains("closed: `logo` (Tab logo)"), "{note}");
    harness.respond(turn, json!({"stopReason": "end_turn"}));
    harness.command(
        1,
        Command::CloseRailTab {
            id: "bench".to_owned(),
        },
    );
    assert!(
        !harness.transcript().rail_tabs.on,
        "the last close turned them off"
    );
    let (turn, note) = ask(&mut harness, "and now");
    assert!(note.contains("turned the right pane's tabs off"), "{note}");
    harness.respond(turn, json!({"stopReason": "end_turn"}));
    let (_, note) = ask(&mut harness, "again");
    assert!(
        !note.contains("right pane"),
        "an unchanged state is not said again"
    );
}

#[test]
fn a_write_to_a_closed_tab_keeps_it_closed_until_reopened() {
    let (mut harness, dir) = with_tabs();
    write(&mut harness, &dir, "logo", "one");
    harness.command(
        1,
        Command::CloseRailTab {
            id: "logo".to_owned(),
        },
    );
    write(&mut harness, &dir, "logo", "two");
    let tabs = &harness.transcript().rail_tabs;
    assert!(tabs.open.is_empty());
    assert_eq!(tabs.closed[0].version, 2);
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
fn a_client_loads_the_current_source_on_its_own_connection() {
    let (mut harness, dir) = with_tabs();
    let receiver = harness.subscribe(7, true, None);
    write(&mut harness, &dir, "bench", "one");
    write(&mut harness, &dir, "bench", "two");
    std::fs::write(rail_tab::file(dir.path(), "bench"), "edited, unpublished").ok();
    drain(&receiver);
    let load = harness.command(
        7,
        Command::LoadRailTab {
            id: "bench".to_owned(),
        },
    );
    let source = drain(&receiver).into_iter().find_map(|msg| match msg {
        ServerMessage::RailTabSource {
            id,
            tab,
            hash,
            source,
        } if id == load => Some((tab, hash, source)),
        _ => None,
    });
    assert_eq!(
        source,
        Some((
            "bench".to_owned(),
            sheprd_chat_protocol::sha256_hex(b"two"),
            Some("two".to_owned()),
        )),
        "the published version, not the file being edited"
    );
    let missing = harness.command(
        7,
        Command::LoadRailTab {
            id: "nope".to_owned(),
        },
    );
    let answer = drain(&receiver).into_iter().find_map(|msg| match msg {
        ServerMessage::RailTabSource { id, source, .. } if id == missing => Some(source),
        _ => None,
    });
    assert_eq!(answer, Some(None));
}

#[cfg(unix)]
#[test]
fn links_in_the_tab_folder_are_not_followed() {
    let (mut harness, dir) = with_tabs();
    let outside = dir.path().join("outside.txt");
    std::fs::write(&outside, "private").ok();
    std::os::unix::fs::symlink(&outside, rail_tab::file(dir.path(), "secret")).ok();
    harness.command(
        1,
        Command::WriteRailTab {
            id: "secret".to_owned(),
            title: "Secret".to_owned(),
        },
    );
    assert!(
        harness.transcript().rail_tabs.open.is_empty(),
        "a linked tab file is refused"
    );

    let target = dir.path().join("target.txt");
    std::fs::write(&target, "keep me").ok();
    std::os::unix::fs::symlink(&target, rail_tab::version_file(dir.path(), "bench", 1)).ok();
    write(&mut harness, &dir, "bench", "one");
    assert_eq!(
        std::fs::read_to_string(&target).ok().as_deref(),
        Some("keep me")
    );
    let kept = rail_tab::version_file(dir.path(), "bench", 1);
    assert!(std::fs::symlink_metadata(&kept).is_ok_and(|meta| meta.is_file()));
}

#[test]
fn turning_tabs_off_before_any_is_written_is_told_once() {
    let (mut harness, _dir) = with_tabs();
    let (turn, note) = ask(&mut harness, "hello");
    assert!(
        !note.contains("right pane"),
        "a fresh chat hears nothing: {note}"
    );
    harness.respond(turn, json!({"stopReason": "end_turn"}));
    harness.command(1, Command::SetRailTabs { on: true });
    let (turn, note) = ask(&mut harness, "show me");
    assert!(note.contains("pressed +"), "{note}");
    harness.respond(turn, json!({"stopReason": "end_turn"}));
    harness.command(1, Command::SetRailTabs { on: false });
    let (turn, note) = ask(&mut harness, "never mind");
    assert!(note.contains("turned the right pane's tabs off"), "{note}");
    harness.respond(turn, json!({"stopReason": "end_turn"}));
    let (_, note) = ask(&mut harness, "again");
    assert!(!note.contains("right pane"), "said once: {note}");
}

#[test]
fn an_unchanged_publish_is_still_announced() {
    let (mut harness, dir) = with_tabs();
    let receiver = harness.subscribe(7, true, None);
    write(&mut harness, &dir, "bench", "one");
    drain(&receiver);
    write(&mut harness, &dir, "bench", "one");
    let announced = drain(&receiver).into_iter().any(|msg| {
        matches!(
            msg,
            ServerMessage::Change {
                change: Change::RailTabWrite { .. },
                ..
            }
        )
    });
    assert!(
        announced,
        "the agent finished the tab even if it did not change"
    );
    assert_eq!(harness.transcript().rail_tabs.open[0].version, 1);
}
