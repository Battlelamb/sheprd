use super::*;

/// A clock well past every edit the tests make.
const NOW: u64 = 1_000_000;

fn shortcut(id: &str, title: &str, text: &str) -> TextShortcut {
    TextShortcut {
        id: id.into(),
        title: title.into(),
        text: text.into(),
        uses: 0,
        pinned: false,
    }
}

fn used(id: &str, title: &str, text: &str, uses: u64) -> TextShortcut {
    TextShortcut {
        id: id.into(),
        title: title.into(),
        text: text.into(),
        uses,
        pinned: false,
    }
}

fn pinned(id: &str, title: &str, text: &str, uses: u64) -> TextShortcut {
    TextShortcut {
        id: id.into(),
        title: title.into(),
        text: text.into(),
        uses,
        pinned: true,
    }
}

fn list(texts: &[&str], updated_ms: u64) -> TextShortcuts {
    TextShortcuts::new(
        texts
            .iter()
            .enumerate()
            .map(|(index, text)| shortcut(&format!("s{index}"), "", text)),
        updated_ms,
    )
}

/// once each has met the app: the newest is taken, then offered to the rest.
#[test]
fn an_edit_here_is_later_than_the_copy_it_replaces() {
    let current = list(&["carry on"], 500);
    let edit = edited(&current, vec![shortcut("a", "", "explain")], 100);
    assert_eq!(edit.updated_ms, 501);
    let edit = edited(&current, vec![shortcut("a", "", "explain")], 900);
    assert_eq!(edit.updated_ms, 900);
    // Bounded as every daemon bounds it.
    let blank = edited(&current, vec![shortcut("a", "", "  ")], 900);
    assert!(blank.shortcuts.is_empty());
}

#[test]
fn a_query_matches_the_label_or_the_text() {
    let named = shortcut("a", "Carry on", "Please continue where you left off");
    assert!(matches(&named, ""));
    assert!(matches(&named, "carry"));
    assert!(matches(&named, "LEFT OFF"));
    assert!(!matches(&named, "review"));
    let untitled = shortcut("b", "", "Review the diff");
    assert!(matches(&untitled, "review"));
}

#[test]
fn a_shortcut_joins_the_draft_a_space_apart() {
    assert_eq!(drafted("", "carry on"), "carry on");
    assert_eq!(drafted("look at", "carry on"), "look at carry on");
    assert_eq!(drafted("look at ", "carry on"), "look at carry on");
    assert_eq!(drafted("first\n", "carry on"), "first\ncarry on");
}

#[test]
fn staging_a_shortcut_appends_a_trailing_newline() {
    assert_eq!(drafted_line("", "carry on"), "carry on\n");
    assert_eq!(drafted_line("  ", "carry on"), "carry on\n");
    assert_eq!(drafted_line("carry on\n", "explain"), "carry on\nexplain\n");
    assert_eq!(drafted_line("look at", "carry on"), "look at carry on\n");
    assert_eq!(drafted_line("look at ", "carry on"), "look at carry on\n");
    assert_eq!(drafted_line("", "already\n"), "already\n");
}

#[test]
fn new_ids_are_ones_every_daemon_keeps() {
    let id = new_id();
    let kept = TextShortcuts::new([shortcut(&id, "", "text")], 1);
    assert_eq!(kept.shortcuts.len(), 1);
    assert_ne!(new_id(), id);
}

#[test]
fn a_hosts_answer_is_bounded_or_nothing() {
    assert_eq!(sync::parse(b"").unwrap(), None);
    assert_eq!(sync::parse(b" \n").unwrap(), None);
    let answer = br#"{"shortcuts":[{"id":"a","title":"","text":"go"},{"id":"bad id","text":"x"}],"updated_ms":7}"#;
    let parsed = sync::parse(answer).unwrap().unwrap();
    assert_eq!(parsed, TextShortcuts::new([shortcut("a", "", "go")], 7));
    assert!(matches!(sync::parse(b"nope"), Err(Error::Answer(_))));
}

#[test]
fn the_host_script_runs_the_subcommand_without_installing() {
    assert!(sync::SCRIPT.contains("shortcuts --offer"));
    assert!(!sync::SCRIPT.contains("install"));
    assert!(sync::SCRIPT.contains("cat >/dev/null"));
}

#[test]
fn the_editor_saves_in_place_preserving_uses_and_pin_and_deletes() {
    let list = vec![
        pinned("a", "", "one", 3),
        used("b", "", "two", 2),
        used("c", "", "three", 0),
    ];
    let ids = |list: &[TextShortcut]| list.iter().map(|own| own.id.clone()).collect::<Vec<_>>();
    let saved = with_saved(&list, shortcut("a", "One", "one!"));
    assert_eq!(ids(&saved), ["a", "b", "c"]);
    assert_eq!(saved[0].title, "One");
    assert_eq!(saved[0].uses, 3, "editing keeps the shortcut's use count");
    assert!(saved[0].pinned, "editing keeps the shortcut's pinned state");
    assert_eq!(
        ids(&with_saved(&list, shortcut("d", "", "four"))),
        ["a", "b", "c", "d"]
    );
    assert_eq!(ids(&without(&list, "b")), ["a", "c"]);
    assert_eq!(ids(&without(&list, "z")), ["a", "b", "c"]);
}

#[test]
fn an_older_daemon_stripping_metadata_keeps_local_state_only_after_proven() {
    let offered = TextShortcuts::with_sort(
        [pinned("b", "", "two", 4), used("a", "", "one", 1)],
        ShortcutSort::Manual,
        100,
    );
    let stripped_same =
        TextShortcuts::new([shortcut("b", "", "two"), shortcut("a", "", "one")], 100);
    // Before proving the daemon drops metadata, an in-flight stripped reply
    // from an older exchange must re-offer a newer local edit rather than
    // acknowledging it.
    let newer_local = TextShortcuts::with_sort(
        [pinned("b", "", "two", 5), used("a", "", "one", 1)],
        ShortcutSort::Manual,
        200,
    );
    assert!(!update_drops_metadata(false, None, &stripped_same));
    assert_eq!(
        settle(&newer_local, 100, stripped_same.clone(), None, false, NOW),
        Settled::Again
    );
    assert!(!acknowledges(&stripped_same, &newer_local, false, false));

    // A refusal with a strictly newer timestamp does not prove `drops_metadata`.
    let stripped_newer =
        TextShortcuts::new([shortcut("b", "", "two"), shortcut("a", "", "one")], 200);
    assert!(!update_drops_metadata(
        false,
        Some(&offered),
        &stripped_newer
    ));

    // Accepting an offer with metadata and answering with stripped entries
    // proves the daemon drops metadata.
    let drops = update_drops_metadata(false, Some(&offered), &stripped_same);
    assert!(drops);
    assert_eq!(
        settle(&offered, 100, stripped_same.clone(), None, drops, NOW),
        Settled::Keep
    );
    assert!(acknowledges(&stripped_same, &offered, true, drops));
    assert_eq!(
        settle(&offered, 100, stripped_newer, None, drops, NOW),
        Settled::Raise(TextShortcuts::with_sort(
            offered.shortcuts.clone(),
            ShortcutSort::Manual,
            200,
        ))
    );

    // Even once proven, an older reply from `offered_ms = 100` cannot settle
    // or acknowledge a newer local edit at `updated_ms = 200`.
    assert_eq!(
        settle(&newer_local, 100, stripped_same.clone(), None, drops, NOW),
        Settled::Again
    );
    assert!(!acknowledges(&stripped_same, &newer_local, false, drops));

    // Seeing metadata clears `drops_metadata` (e.g. after daemon upgrade).
    assert!(!update_drops_metadata(true, Some(&offered), &offered));
}

#[test]
fn an_edit_after_the_largest_stamp_does_not_overflow() {
    let current = list(&["carry on"], u64::MAX);
    assert_eq!(edited(&current, Vec::new(), NOW).updated_ms, u64::MAX);
}

#[test]
fn a_newer_copy_on_a_computer_is_taken() {
    let current = list(&["carry on"], 10);
    let stood = list(&["carry on", "explain"], 20);
    assert_eq!(
        settle(&current, 10, stood.clone(), None, false, NOW),
        Settled::Take(stood)
    );
}

#[test]
fn a_computer_holding_these_shortcuts_changes_nothing() {
    let current = list(&["carry on"], 10);
    assert_eq!(
        settle(&current, 10, current.clone(), None, false, NOW),
        Settled::Keep
    );
    // A daemon whose clock runs behind stamps them by its own: the stamp
    // here is never lowered to match.
    assert_eq!(
        settle(&current, 10, list(&["carry on"], 8), None, false, NOW),
        Settled::Keep
    );
}

#[test]
fn an_edit_made_during_an_exchange_is_offered_again() {
    let current = list(&["explain"], 30);
    assert_eq!(
        settle(&current, 10, list(&["carry on"], 10), None, false, NOW),
        Settled::Again
    );
    // Unless the computer's copy is newer still, which wins whole.
    let later = list(&["review"], 40);
    assert_eq!(
        settle(&current, 10, later.clone(), None, false, NOW),
        Settled::Take(later)
    );
}

#[test]
fn a_delayed_answer_cannot_undo_a_save_made_since() {
    // X goes to two computers at 5000; the first takes it at 4000, by a
    // slower clock. The stamp here stays 5000, so a save comes after it.
    let x = list(&["carry on"], 5_000);
    assert_eq!(
        settle(&x, 5_000, list(&["carry on"], 4_000), None, false, NOW),
        Settled::Keep
    );
    let y = edited(&x, vec![shortcut("y", "", "review")], 4_500);
    assert_eq!(y.updated_ms, 5_001);
    // The second computer's answer, X at 5000, arrives late: Y stands.
    let known = list(&["old"], 1);
    assert_eq!(
        settle(&y, 5_000, x, Some(&known), false, NOW),
        Settled::Again
    );
}

#[test]
fn an_edit_on_a_computer_with_a_slower_clock_is_taken() {
    // This clock runs ahead; the host took the list at 4000.
    let current = list(&["carry on"], 5_000);
    let held = list(&["carry on"], 4_000);
    assert!(
        !offers(5_000, Some(5_000)),
        "an edit the host holds is not offered again"
    );
    // A phone edits there, stamped by the host's slower clock.
    let phone = list(&["review the diff"], 4_500);
    assert_eq!(
        settle(&current, 5_000, phone, Some(&held), false, NOW),
        Settled::Take(list(&["review the diff"], 5_001)),
        "taken after the copy it replaces, so it goes on to the others"
    );
    // The same answer heard twice is not an edit made there: the host
    // does not hold the copy after all, so it is offered again.
    let again = list(&["old"], 4_000);
    assert_eq!(
        settle(&current, 5_000, again.clone(), Some(&again), false, NOW),
        Settled::Again
    );
}

#[test]
fn an_answer_edited_far_in_the_future_is_not_taken() {
    let current = list(&["carry on"], 10);
    let ahead = list(&["from a fast clock"], NOW + FUTURE_TOLERANCE_MS + 1);
    assert_eq!(settle(&current, 10, ahead, None, false, NOW), Settled::Keep);
    let slightly = list(&["a minute ahead"], NOW + 60_000);
    assert_eq!(
        settle(&current, 10, slightly.clone(), None, false, NOW),
        Settled::Take(slightly)
    );
    assert_eq!(
        settle(&current, 10, list(&["max"], u64::MAX), None, false, NOW),
        Settled::Keep
    );
}

/// Three computers holding copies of different ages converge on the newest
/// once each has met the app: the newest is taken, then offered to the rest.
#[test]
fn computers_converge_on_the_latest_edit() {
    use sheprd_remote_control::control::edited::Edited;
    let mut computers = [
        list(&["old"], 10),
        list(&["newest"], 30),
        list(&["middle"], 20),
    ];
    let mut known: [Option<TextShortcuts>; 3] = Default::default();
    let mut held: [Option<u64>; 3] = Default::default();
    let mut copy = TextShortcuts::default();
    // Two rounds: the first finds the newest, the second hands it on.
    for _ in 0..2 {
        for ((computer, known), held) in computers.iter_mut().zip(&mut known).zip(&mut held) {
            let offered_ms = copy.updated_ms;
            if offers(copy.updated_ms, *held) {
                *computer = computer.clone().merged(copy.clone(), 100);
            }
            let before = known.replace(computer.clone());
            match settle(
                &copy,
                offered_ms,
                computer.clone(),
                before.as_ref(),
                false,
                NOW,
            ) {
                Settled::Take(taken) | Settled::Raise(taken) => copy = taken,
                Settled::Again => *held = None,
                Settled::Keep => {}
            }
            if computer.shortcuts == copy.shortcuts {
                *held = Some(copy.updated_ms);
            }
        }
    }
    assert_eq!(copy.shortcuts, list(&["newest"], 30).shortcuts);
    assert!(
        computers
            .iter()
            .all(|computer| computer.shortcuts == copy.shortcuts)
    );
}

#[test]
fn a_later_time_for_the_same_shortcuts_is_kept() {
    // A phone edited the list and changed it back, at 300 there.
    let current = list(&["carry on"], 100);
    let back = list(&["carry on"], 300);
    assert_eq!(
        settle(&current, 100, back.clone(), None, false, NOW),
        Settled::Raise(back.clone())
    );
    // So a save here, by a clock reading 250, still comes after it.
    let save = edited(&back, vec![shortcut("s", "", "review")], 250);
    assert_eq!(save.updated_ms, 301);
}

#[test]
fn an_edit_and_its_undo_made_here_still_reach_a_computer_that_was_away() {
    use sheprd_remote_control::control::edited::Edited;
    // The host held A, edited here at 100, then went away.
    let held = Some(100);
    // Here: B at 200, then back to A at 300. There: C at 250.
    let current = list(&["carry on"], 300);
    let host = list(&["from the host"], 250);
    assert!(
        offers(current.updated_ms, held),
        "matching text is no proof it was received"
    );
    // The host takes the later edit, stamped by its own clock.
    let stood = host.clone().merged(current.clone(), 260);
    assert_eq!(stood.shortcuts, current.shortcuts);
    assert_eq!(
        settle(&current, 300, stood, Some(&host), false, NOW),
        Settled::Keep
    );
}

#[test]
fn the_read_script_offers_nothing() {
    assert!(sync::READ_SCRIPT.contains("shortcuts 2>"));
    assert!(!sync::READ_SCRIPT.contains("--offer"));
    assert!(!sync::READ_SCRIPT.contains("install"));
}

fn issue_prompt() -> TextShortcut {
    use sheprd_remote_control::control::shortcuts::ISSUE_PROMPT_ID;
    shortcut(
        ISSUE_PROMPT_ID,
        "Issue worktree prompt",
        "Work on {repository}#{number}: {url}",
    )
}

/// The phones' issue prompt is hidden here, yet every edit made here keeps
/// it: adding, editing, and deleting others, and taking a phone's edit.
#[test]
fn edits_here_keep_the_hidden_issue_prompt() {
    let list = vec![used("a", "", "one", 2), issue_prompt()];
    let kept = |list: &[TextShortcut]| list.contains(&issue_prompt());
    assert!(kept(&with_saved(&list, shortcut("a", "One", "one!"))));
    assert!(kept(&with_saved(&list, shortcut("b", "", "two"))));
    assert!(kept(&without(&list, "a")));
    let current = TextShortcuts::new(list.clone(), 10);
    let sorted = edited_with_sort(
        &current,
        current.shortcuts.clone(),
        ShortcutSort::Manual,
        NOW,
    );
    assert!(kept(&sorted.shortcuts));
    // A phone edits the prompt: the copy here takes it whole.
    let mut edited_prompt = issue_prompt();
    edited_prompt.text = "Fix {url}".into();
    let phone = TextShortcuts::new([used("a", "", "one", 2), edited_prompt.clone()], 20);
    let Settled::Take(taken) = settle(&current, 10, phone, None, false, NOW) else {
        panic!("a newer copy is taken");
    };
    assert!(taken.shortcuts.contains(&edited_prompt));
}

#[gpui::test]
fn the_store_keeps_the_issue_prompt_through_every_edit(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        Store::hold(
            cx,
            TextShortcuts::new(
                [
                    shortcut("a", "", "one"),
                    issue_prompt(),
                    shortcut("b", "", "two"),
                ],
                1,
            ),
        );
        let kept = |cx: &App| {
            Store::current(cx)
                .shortcuts
                .iter()
                .any(|own| *own == issue_prompt())
        };
        Store::record_use(
            cx,
            sheprd_remote_control::control::shortcuts::ISSUE_PROMPT_ID,
        );
        assert_eq!(Store::current(cx).updated_ms, 1, "no use is recorded");
        Store::record_use(cx, "b");
        assert!(kept(cx));
        Store::set_sort(cx, ShortcutSort::Manual);
        Store::move_shortcut(cx, "a", true);
        assert!(kept(cx));
        Store::toggle_pin(cx, "a");
        assert!(kept(cx));
        let list = Store::current(cx);
        let shown: Vec<_> = list.visible().map(|own| own.id.as_str()).collect();
        assert_eq!(shown, ["a", "b"]);
        Store::set(cx, without(&list.shortcuts, "a"));
        assert!(kept(cx));
    });
}

#[gpui::test]
fn a_secondary_takes_the_newest_copy_until_it_edits_its_own(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Store {
            sharing: true,
            read_only: true,
            ..Store::default()
        });
        Store::read(cx, "studio", Some(list(&["new"], 20)));
        Store::read(cx, "laptop", Some(list(&["old"], 10)));
        assert_eq!(
            Store::current(cx).shortcuts[0].text,
            "new",
            "the newest stands"
        );

        Store::set(cx, vec![shortcut("a", "", "mine")]);
        assert!(cx.global::<Store>().kept);
        assert!(
            cx.global::<Store>().links.values().all(|link| !link.due),
            "nothing is offered to a computer"
        );
        Store::read(cx, "studio", Some(list(&["newer"], u64::MAX)));
        assert_eq!(Store::current(cx).shortcuts[0].text, "mine");
    });
}

#[gpui::test]
fn a_secondary_keeps_the_newest_time_of_the_same_shortcuts(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Store {
            sharing: true,
            read_only: true,
            ..Store::default()
        });
        Store::read(cx, "studio", Some(list(&["a"], 100)));
        Store::read(cx, "laptop", Some(list(&["a"], 300)));
        Store::read(cx, "phone", Some(list(&["b"], 200)));
        assert_eq!(Store::current(cx).shortcuts[0].text, "a");
        assert_eq!(Store::current(cx).updated_ms, 300);
    });
}

#[test]
fn an_unedited_peer_does_not_overwrite_defaults_or_edits() {
    let defaults = TextShortcuts::defaults();
    let empty_unedited = TextShortcuts::default();
    assert_eq!(
        settle(&defaults, 0, empty_unedited.clone(), None, false, NOW),
        Settled::Keep,
        "an older unedited daemon returning empty does not clear defaults"
    );
    // An explicitly emptied list (updated_ms > 0) does replace defaults.
    let cleared = TextShortcuts::new([], 10);
    assert_eq!(
        settle(&defaults, 0, cleared.clone(), None, false, NOW),
        Settled::Take(cleared)
    );
    // Once edited locally, an unedited peer reply asks to re-offer.
    let mine = list(&["custom"], 50);
    assert_eq!(
        settle(&mine, 50, empty_unedited, None, false, NOW),
        Settled::Again
    );
}

#[gpui::test]
fn store_install_seeds_defaults_and_add_defaults_merges_missing(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        Store::install(cx);
        let initial = Store::current(cx);
        assert_eq!(*initial, TextShortcuts::defaults());
        assert_eq!(initial.updated_ms, 0);

        // Replacing with a custom list and calling add_defaults appends all
        // missing defaults while keeping the custom entry intact.
        Store::set(cx, vec![pinned("custom", "Mine", "Do mine", 4)]);
        let before_ms = Store::current(cx).updated_ms;
        Store::add_defaults(cx);
        let after = Store::current(cx);
        assert!(after.updated_ms > before_ms);
        assert_eq!(after.shortcuts[0].id, "custom");
        assert_eq!(after.shortcuts[0].uses, 4);
        assert!(after.shortcuts[0].pinned);
        assert_eq!(
            after.shortcuts.len(),
            1 + TextShortcuts::defaults().shortcuts.len()
        );
        // Calling add_defaults again when none are missing is a no-op.
        let stamped = after.updated_ms;
        Store::add_defaults(cx);
        assert_eq!(Store::current(cx).updated_ms, stamped);
    });
}

#[gpui::test]
fn a_secondary_keeps_defaults_when_a_host_is_unedited(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Store {
            list: Arc::new(TextShortcuts::defaults()),
            sharing: true,
            read_only: true,
            ..Store::default()
        });
        Store::read(cx, "old-host", Some(TextShortcuts::default()));
        assert_eq!(*Store::current(cx), TextShortcuts::defaults());
        // Once a host has an edited copy (even empty), the secondary takes it.
        let edited_empty = TextShortcuts::new([], 25);
        Store::read(cx, "studio", Some(edited_empty.clone()));
        assert_eq!(*Store::current(cx), edited_empty);
    });
}
