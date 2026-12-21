use super::*;

#[test]
fn the_panes_seen_last_come_first() {
    let mut seen = Seen::default();
    seen.note(["p1"]);
    seen.note(["p2", "p3", "p2"]);
    assert_eq!(seen.recency("p2"), Some(0));
    assert_eq!(seen.recency("p3"), Some(1));
    assert_eq!(seen.recency("p1"), Some(2));
    seen.note(["p1"]);
    assert_eq!(seen.recency("p1"), Some(0));
    assert_eq!(seen.recency("p2"), Some(1));
    assert_eq!(seen.recency("p9"), None);
}

#[test]
fn seen_panes_stay_bounded() {
    let mut seen = Seen::default();
    for n in 0..=MAX_SEEN {
        seen.note([format!("p{n}").as_str()]);
    }
    assert_eq!(seen.recency(&format!("p{MAX_SEEN}")), Some(0));
    assert_eq!(seen.recency("p0"), None);
}

#[test]
fn a_chat_just_left_ranks_above_one_never_seen() {
    let mut seen = Seen::default();
    seen.note(["left"]);
    seen.note(["now"]);
    let on_screen = ["now".to_owned()];
    let holding = ["files".to_owned()];
    let rank = |pane| seen.rank(pane, Some("now"), &on_screen, &holding);
    assert_eq!(rank("now"), 0);
    assert_eq!(rank("files"), 2);
    assert_eq!(rank("left"), 4);
    assert_eq!(rank("never"), u8::MAX);
    assert_eq!(seen.rank("now", None, &[], &[]), 3);
}

#[test]
fn a_resting_chat_starts_its_visual_workers_afresh() {
    let target = Target {
        endpoint: "0123456789abcdef0123456789abcdef".parse().unwrap(),
        existing: None,
        pane_id: "p1".into(),
        route: crate::chat::Route::Local,
        surface: crate::chat::Surface::Herdr,
    };
    let mut pane = ChatPane::new(target);
    let before = pane.prepared.visuals.generation.clone();
    pane.rest();
    // A job of the old generation finishing later finds no match.
    assert!(!std::rc::Rc::ptr_eq(
        &before,
        &pane.prepared.visuals.generation
    ));
}

#[test]
fn set_aside_counts_refused_and_evicted_panes_as_discarded() {
    let mut chats = super::super::Chats::default();
    let now = Instant::now();
    let make_target = |n: usize, remote: bool| Target {
        endpoint: format!("{n:032x}").parse().unwrap(),
        existing: None,
        pane_id: format!("p{n}"),
        route: if remote {
            crate::chat::Route::Ssh("user@studio".into())
        } else {
            crate::chat::Route::Local
        },
        surface: crate::chat::Surface::Herdr,
    };

    // Unsynced pane is refused by Resting and counted as discarded.
    let refused = chats.set_aside(ChatPane::new(make_target(0, true)), now);
    assert_eq!(
        refused,
        Aside {
            rested: false,
            discarded_remote: Some(true),
        }
    );

    let synced_pane = |n: usize, remote: bool| {
        let mut pane = ChatPane::new(make_target(n, remote));
        pane.session.begin();
        pane.session
            .receive(sheprd_chat_protocol::ServerMessage::Welcome {
                agent: "claude".into(),
                pane: Some(pane.target.pane_id.clone()),
                version: sheprd_chat_protocol::VERSION,
            })
            .unwrap();
        pane.session
            .receive(sheprd_chat_protocol::ServerMessage::Snapshot {
                cursor: sheprd_chat_protocol::Cursor::new_epoch(),
                transcript: Box::default(),
            })
            .unwrap();
        pane
    };

    // Filling Resting up to MAX_RESTING keeps every pane with no eviction.
    for n in 1..=MAX_RESTING {
        let aside = chats.set_aside(synced_pane(n, n == 1), now);
        assert_eq!(
            aside,
            Aside {
                rested: true,
                discarded_remote: None,
            }
        );
    }
    // One more rests and evicts the oldest resting pane (p1, which was remote).
    let evicted = chats.set_aside(synced_pane(MAX_RESTING + 1, false), now);
    assert_eq!(
        evicted,
        Aside {
            rested: true,
            discarded_remote: Some(true),
        }
    );
}

#[test]
fn a_resting_creator_is_found_but_a_reused_pane_is_not() {
    use crate::chat::{Route, Surface};
    use sheprd_chat_protocol::{Cursor, EndpointId, ServerMessage, Transcript, VERSION};
    let target = |pane: &str| Target {
        endpoint: EndpointId::random(),
        existing: None,
        pane_id: pane.into(),
        route: Route::Local,
        surface: Surface::Herdr,
    };
    let mut chats = super::super::Chats::default();
    let parent = ChatPane::new(target("p1"));
    let mut transcript = Transcript::new("Codex");
    transcript.creator = Some(parent.chat_target.clone());
    let mut child = ChatPane::new(target("p2"));
    child.session.begin();
    child
        .session
        .receive(ServerMessage::Welcome {
            agent: "Codex".into(),
            pane: Some("p2".into()),
            version: VERSION,
        })
        .unwrap();
    child
        .session
        .receive(ServerMessage::Snapshot {
            cursor: Cursor::new_epoch(),
            transcript: Box::new(transcript),
        })
        .unwrap();
    chats.resting.panes.push_back((parent, Instant::now()));
    assert_eq!(chats.creator_of(&child).unwrap().target.pane_id, "p1");
    chats.resting.retain(&[]);
    chats.panes.push(ChatPane::new(target("p1")));
    assert!(chats.creator_of(&child).is_none());
}
