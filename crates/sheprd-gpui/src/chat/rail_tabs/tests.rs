use std::time::{Duration, Instant};

use sheprd_chat_protocol::{RailTab, RailTabs};

use super::{Front, TabsUi, UNDO, is_tab, key};

fn tab(id: &str, version: u32) -> RailTab {
    RailTab {
        id: id.to_owned(),
        title: id.to_owned(),
        source: "return sheprd.mod {}".to_owned(),
        version,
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
    ui.front = Front::Asked;
    ui.sync(&open(&[tab("logo", 1)]));
    assert_eq!(ui.front, Front::Asked, "nothing new was written yet");
    ui.sync(&open(&[tab("logo", 1), tab("bench", 1)]));
    assert_eq!(ui.front, Front::Tab("bench".to_owned()));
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
    ui.undone();
    assert_eq!(ui.undoable(now), None);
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
