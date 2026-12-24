use std::time::{Duration, Instant};

use sheprd_chat_protocol::{ClientMessage, Command, RailTab, RailTabs, Rejection, sha256_hex};

use super::{Front, Sources, TabsUi, UNDO, is_tab, key};

const SOURCE: &str = "return sheprd.mod {}";

fn tab(id: &str, version: u32) -> RailTab {
    RailTab {
        id: id.to_owned(),
        title: id.to_owned(),
        version,
        hash: sha256_hex(format!("{SOURCE}{version}").as_bytes()),
    }
}

fn open(tabs: &[RailTab]) -> RailTabs {
    RailTabs {
        on: true,
        open: tabs.to_vec(),
        closed: Vec::new(),
    }
}

#[test]
fn the_tab_the_agent_writes_after_plus_comes_to_the_front() {
    let mut ui = TabsUi::default();
    ui.sync(&open(&[tab("logo", 1)]));
    assert_eq!(
        ui.front,
        Front::Context,
        "a tab alone never steals the front"
    );
    ui.show_blank();
    ui.sync(&open(&[tab("logo", 1)]));
    assert_eq!(ui.front, Front::Blank, "nothing new was written yet");
    ui.sync(&open(&[tab("logo", 1), tab("bench", 1)]));
    assert_eq!(ui.front, Front::Tab("bench".to_owned()));
    assert!(!ui.blank, "the written tab took the empty one's place");
}

#[test]
fn an_empty_tab_left_behind_stays_until_a_new_tab_fills_it() {
    let mut ui = TabsUi::default();
    ui.sync(&open(&[tab("logo", 1)]));
    ui.show_blank();
    ui.front = Front::Context;
    ui.sync(&open(&[tab("logo", 2)]));
    assert!(ui.blank, "an update to another tab leaves it");
    ui.sync(&open(&[tab("logo", 2), tab("bench", 1)]));
    assert!(!ui.blank);
    assert_eq!(ui.front, Front::Context, "the front is not stolen");
    ui.show_blank();
    ui.close_blank();
    assert!(!ui.blank);
    assert_eq!(ui.front, Front::Context);
}

#[test]
fn a_new_version_behind_another_tab_is_marked_until_shown() {
    let mut ui = TabsUi::default();
    let logo = tab("logo", 1);
    ui.sync(&open(std::slice::from_ref(&logo)));
    ui.show(&logo);
    assert!(!ui.unseen(&logo), "in front");
    ui.front = Front::Context;
    assert!(!ui.unseen(&logo), "seen at version 1");
    let logo = tab("logo", 2);
    ui.sync(&open(std::slice::from_ref(&logo)));
    assert!(ui.unseen(&logo));
    ui.show(&logo);
    assert!(!ui.unseen(&logo));
}

#[test]
fn closing_the_tab_in_front_returns_to_the_context_and_offers_undo() {
    let mut ui = TabsUi::default();
    let logo = tab("logo", 1);
    ui.show(&logo);
    let now = Instant::now();
    ui.closed("logo", now);
    assert_eq!(ui.front, Front::Context);
    assert_eq!(ui.undoable(now + Duration::from_secs(1)), Some("logo"));
    assert_eq!(ui.undoable(now + UNDO), None);
    ui.reopening("logo");
    assert_eq!(ui.undoable(now), None);
}

/// Tabs with `open` open and `closed` closed.
fn with_closed(open: &[RailTab], closed: &[RailTab]) -> RailTabs {
    RailTabs {
        on: true,
        open: open.to_vec(),
        closed: closed.to_vec(),
    }
}

#[test]
fn a_front_tab_closed_on_another_client_gives_way_to_the_context() {
    let mut ui = TabsUi::default();
    let logo = tab("logo", 1);
    ui.sync(&open(std::slice::from_ref(&logo)));
    ui.show(&logo);
    ui.sync(&with_closed(&[], std::slice::from_ref(&logo)));
    assert_eq!(ui.front, Front::Context);
}

#[test]
fn a_reopened_tab_stays_in_front_until_the_program_reopens_it() {
    let mut ui = TabsUi::default();
    let logo = tab("logo", 1);
    let closed = with_closed(&[], std::slice::from_ref(&logo));
    ui.sync(&closed);
    ui.reopening("logo");
    ui.sync(&closed);
    assert_eq!(ui.front, Front::Tab("logo".to_owned()), "still on its way");
    ui.sync(&open(std::slice::from_ref(&logo)));
    ui.sync(&closed);
    assert_eq!(ui.front, Front::Context, "closed again after the reopen");
}

#[test]
fn a_refused_plus_drops_its_empty_tab() {
    let mut ui = TabsUi::default();
    let command = sheprd_chat_protocol::CommandId::random();
    ui.add_blank(command);
    assert_eq!(ui.asking(), Some(command));
    ui.answered(None);
    assert_eq!(ui.front, Front::Blank, "accepted: the tab stays");
    ui.add_blank(command);
    ui.answered(Some(Rejection::NotReady));
    assert_eq!(ui.front, Front::Context);
    assert!(!ui.blank);
    assert_eq!(ui.asking(), None);
}

#[test]
fn a_front_tab_that_closed_elsewhere_gives_way() {
    let mut ui = TabsUi::default();
    let logo = tab("logo", 1);
    ui.sync(&open(std::slice::from_ref(&logo)));
    ui.show(&logo);
    ui.sync(&RailTabs::default());
    assert_eq!(ui.front, Front::Context);
}

#[test]
fn tab_keys_are_stable_and_apart_from_messages() {
    assert_eq!(key("logo"), key("logo"));
    assert_ne!(key("logo"), key("bench"));
    assert!(is_tab(key("logo")));
    assert!(!is_tab((sheprd_chat_protocol::EntryId(3), 0)));
}

/// The command id `sources` sent to load `tab`.
fn asked(sources: &mut Sources, tab: &RailTab) -> sheprd_chat_protocol::CommandId {
    match sources.request(tab) {
        Some(ClientMessage::Command {
            command: Command::LoadRailTab { id: asked },
            id,
        }) if asked == tab.id => id,
        other => panic!("expected a LoadRailTab, got {other:?}"),
    }
}

#[test]
fn a_tab_source_is_asked_once_per_version_and_kept_by_hash() {
    let mut sources = Sources::default();
    let one = tab("bench", 1);
    let command = asked(&mut sources, &one);
    assert!(sources.request(&one).is_none(), "already asked");
    let text = format!("{SOURCE}1");
    assert!(sources.receive(
        command,
        one.id.clone(),
        one.hash.clone(),
        Some(text.clone())
    ));
    assert_eq!(
        sources.get(&one).map(|source| source.to_string()),
        Some(text)
    );
    assert!(sources.request(&one).is_none(), "already held");
    let two = tab("bench", 2);
    assert!(
        sources.get(&two).is_none(),
        "a new version is not the old source"
    );
    asked(&mut sources, &two);
}

#[test]
fn a_source_that_does_not_match_its_hash_fails_without_asking_again() {
    let mut sources = Sources::default();
    let one = tab("bench", 1);
    let command = asked(&mut sources, &one);
    let other = Some("return sheprd.mod { tampered = true }".to_owned());
    assert!(sources.receive(command, one.id.clone(), one.hash.clone(), other));
    assert!(sources.get(&one).is_none());
    assert!(sources.failed(&one));
    assert!(
        sources.request(&one).is_none(),
        "a failed version is not retried"
    );
}

#[test]
fn a_refused_load_fails_and_an_unrelated_answer_is_ignored() {
    let mut sources = Sources::default();
    let one = tab("bench", 1);
    let command = asked(&mut sources, &one);
    let stray = sheprd_chat_protocol::CommandId::random();
    assert!(!sources.receive(stray, one.id.clone(), one.hash.clone(), None));
    assert!(!sources.failed(&one));
    assert!(sources.acked(command, Some(Rejection::Other)));
    assert!(sources.failed(&one));
}

#[test]
fn a_load_lost_with_its_connection_is_asked_again() {
    let mut sources = Sources::default();
    let one = tab("bench", 1);
    asked(&mut sources, &one);
    assert!(sources.request(&one).is_none());
    sources.lost();
    asked(&mut sources, &one);
}

#[test]
fn an_unchanged_publish_still_fills_the_empty_tab() {
    let mut ui = TabsUi::default();
    let logo = tab("logo", 1);
    let tabs = open(std::slice::from_ref(&logo));
    ui.sync(&tabs);
    ui.add_blank(sheprd_chat_protocol::CommandId::random());
    ui.sync(&tabs);
    assert_eq!(ui.front, Front::Blank, "no new version");
    ui.written("logo", &tabs);
    assert_eq!(ui.front, Front::Tab("logo".to_owned()));
}

#[test]
fn reopening_a_closed_tab_keeps_the_empty_one() {
    let mut ui = TabsUi::default();
    let logo = tab("logo", 1);
    let closed = with_closed(&[], std::slice::from_ref(&logo));
    ui.sync(&closed);
    ui.show_blank();
    ui.reopening("logo");
    ui.sync(&open(std::slice::from_ref(&logo)));
    assert!(ui.blank, "the agent wrote nothing");
    ui.sync(&open(&[logo, tab("bench", 1)]));
    assert!(!ui.blank, "a new tab fills it");
}

#[test]
fn a_tab_asked_to_close_is_not_open_until_it_is_reopened() {
    let mut ui = TabsUi::default();
    let tabs = open(&[tab("logo", 1)]);
    ui.sync(&tabs);
    assert!(ui.any_open(&tabs));
    ui.close_sent("logo");
    ui.sync(&tabs);
    assert!(!ui.any_open(&tabs), "the program has yet to close it");
    ui.reopening("logo");
    assert!(ui.any_open(&tabs));
}
