//! The panel over real windows, and how it moves between agents.

use super::{
    InboxConfig, Shown,
    items::{Item, Kind, last_said},
    panel::{ARRIVING, Panel, SETTLE},
    samples::samples,
};
use crate::{
    SheprdWindow,
    agent_answers::Outbox,
    chat::Surface,
    overview::{
        Marks, State,
        tests::answers::{ask, attach, permission, sent},
    },
    sidebar::layout_tests::{fixture_window, snapshot},
    state::ConnectionStatus,
};
use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use sheprd_chat_protocol::{Command, Cursor, Entry, EntryId, EntryKind, PermissionId, Transcript};
use sheprd_client::protocol::AgentStatus;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// A main window with two agents waiting, `p0` and `p1`, and one finished.
fn main(cx: &mut TestAppContext) -> (WindowHandle<SheprdWindow>, Entity<SheprdWindow>) {
    let window = cx.add_window(|window, cx| {
        let mut view = fixture_window(window, cx);
        let mut shown = snapshot(2);
        for agent in &mut shown.agents {
            agent.agent_status = AgentStatus::Blocked;
        }
        let mut done = shown.agents[0].clone();
        done.pane_id = "done".into();
        done.agent_status = AgentStatus::Done;
        shown.agents.push(done);
        view.live.snapshot = Some(Arc::new(shown));
        view.live.status = ConnectionStatus::Connected;
        view
    });
    let view = window.entity(cx).unwrap();
    (window, view)
}

/// The open panel, its choices taking presses.
fn open(cx: &mut TestAppContext) -> WindowHandle<Panel> {
    cx.update(super::toggle);
    cx.run_until_parked();
    let panel = shown(cx).unwrap();
    panel
        .update(cx, |panel, _, _| panel.arrived = None)
        .unwrap();
    panel
}

fn shown(cx: &mut TestAppContext) -> Option<WindowHandle<Panel>> {
    cx.update(|cx| match cx.default_global::<Shown>() {
        Shown::Open(panel) => Some(*panel),
        _ => None,
    })
}

fn pane(panel: &WindowHandle<Panel>, cx: &mut TestAppContext) -> String {
    let at = |panel: &mut Panel| {
        let item = &panel.items[panel.position().unwrap()];
        item.row.reply_pane().unwrap().1.to_owned()
    };
    panel.update(cx, |panel, _, _| at(panel)).unwrap()
}

#[gpui::test]
fn the_command_opens_it_and_closes_it(cx: &mut TestAppContext) {
    let (window, _) = main(cx);
    open(cx);
    cx.update(super::toggle);
    cx.run_until_parked();
    assert!(shown(cx).is_none());
    assert_eq!(cx.windows().len(), 1);
    // Escape does too, and the app does not stay open for it alone.
    let panel = open(cx);
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(shown(cx).is_none());
    open(cx);
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.windows().is_empty());
}

#[gpui::test]
fn a_number_answers_the_chosen_agent_in_its_window(cx: &mut TestAppContext) {
    let (window, view) = main(cx);
    view.update(cx, |view, _| {
        attach(view, "p0", Surface::Herdr, vec![permission(4)]);
    });
    let panel = open(cx);
    assert_eq!(pane(&panel, cx), "p0");
    let mut panel_cx = VisualTestContext::from_window(panel.into(), cx);
    panel_cx.simulate_keystrokes("9 2 1");
    let mut main_cx = VisualTestContext::from_window(window.into(), cx);
    // One answer, and only the first number that names one.
    assert_eq!(
        sent(&view, &mut main_cx, "p0"),
        [Command::Answer {
            option: "always".into(),
            permission: PermissionId(4),
        }]
    );
    panel
        .update(cx, |panel, _, cx| {
            let done = panel.done.as_ref().unwrap();
            assert_eq!(done.choice, 1);
            // It stays a moment, then the next one waiting comes up, which
            // the press before was not meant for.
            let now = Instant::now();
            panel.refresh(now, cx);
            assert!(panel.done.is_some());
            panel.refresh(now + SETTLE, cx);
            assert!(panel.done.is_none());
            assert!(!panel.takes_choice(now + SETTLE, cx));
            assert!(panel.takes_choice(now + SETTLE + ARRIVING, cx));
        })
        .unwrap();
    assert_eq!(pane(&panel, cx), "p1");
}

#[gpui::test]
fn a_request_that_changed_takes_no_answer(cx: &mut TestAppContext) {
    let (window, view) = main(cx);
    view.update(cx, |view, _| {
        attach(view, "p0", Surface::Herdr, vec![permission(4)]);
    });
    let panel = open(cx);
    view.update(cx, |view, _| {
        ask(view, "p0", Cursor::new_epoch(), vec![permission(4)]);
    });
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1");
    panel
        .update(cx, |panel, _, cx| {
            assert!(panel.done.is_none());
            assert!(panel.notice.is_some());
            // What it asks now came up by itself.
            assert!(!panel.takes_choice(Instant::now(), cx));
        })
        .unwrap();
    let mut main_cx = VisualTestContext::from_window(window.into(), cx);
    assert!(sent(&view, &mut main_cx, "p0").is_empty());
}

#[gpui::test]
fn another_agent_chosen_in_the_pause_is_not_marked_answered(cx: &mut TestAppContext) {
    let (_, view) = main(cx);
    view.update(cx, |view, _| {
        attach(view, "p0", Surface::Herdr, vec![permission(4)]);
    });
    let panel = open(cx);
    let mut keys = VisualTestContext::from_window(panel.into(), cx);
    keys.simulate_keystrokes("1");
    keys.run_until_parked();
    assert!(keys.debug_bounds("inbox-sent").is_some());
    keys.simulate_keystrokes("down");
    keys.run_until_parked();
    assert!(keys.debug_bounds("inbox-sent").is_none());
    assert_eq!(pane(&panel, cx), "p1");
    panel
        .update(cx, |panel, _, cx| {
            let now = Instant::now();
            assert!(panel.takes_choice(now, cx));
            // Nor does the end of the pause move on from it.
            panel.refresh(now + SETTLE, cx);
        })
        .unwrap();
    assert_eq!(pane(&panel, cx), "p1");
}

#[gpui::test]
fn an_answer_never_taken_redraws_its_choices(cx: &mut TestAppContext) {
    let (_, view) = main(cx);
    view.update(cx, |view, _| {
        attach(view, "p0", Surface::Herdr, vec![permission(4)]);
    });
    let panel = open(cx);
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1 down up");
    panel
        .update(cx, |panel, _, cx| {
            let now = Instant::now();
            panel.refresh(now, cx);
            assert!(!panel.takes_choice(now, cx));
            assert!(!panel.refresh(now, cx));
            // As once it has waited long enough.
            cx.set_global(Outbox::default());
            assert!(panel.refresh(now, cx));
            assert!(panel.takes_choice(now, cx));
        })
        .unwrap();
}

#[gpui::test]
fn a_pinned_agent_at_work_counts_as_working(cx: &mut TestAppContext) {
    let (_, view) = main(cx);
    view.update(cx, |view, cx| {
        let mut shown = (**view.live.snapshot.as_ref().unwrap()).clone();
        shown.agents[0].agent_status = AgentStatus::Working;
        view.live.snapshot = Some(Arc::new(shown));
        let rows = view.overview_rows(cx);
        let row = rows.iter().find(|row| row.state == State::Working);
        let mut marks = Marks::default();
        assert!(marks.toggle_pin(&row.unwrap().key));
        cx.set_global(marks);
        assert!(view.overview_sections(cx).working.is_empty());
    });
    cx.update(|cx| assert_eq!(super::items::gather(cx).1, 1));
}

#[gpui::test]
fn an_agent_in_a_terminal_is_opened_in_its_window(cx: &mut TestAppContext) {
    let (_, view) = main(cx);
    view.update(cx, |view, _| {
        view.config.sidebar_style.activity_bar = true;
    });
    let panel = open(cx);
    panel
        .update(cx, |panel, _, _| {
            assert_eq!(panel.items.len(), 3);
            let first = &panel.items[0];
            assert_eq!(first.kind, Kind::Waits { chat: false });
            assert_eq!(first.choices().len(), 1);
            assert_eq!(panel.items[2].kind, Kind::Finished(None));
        })
        .unwrap();
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1");
    cx.run_until_parked();
    assert!(shown(cx).is_none());
    assert_eq!(cx.windows().len(), 1);
}

#[gpui::test]
fn arrows_choose_and_a_held_number_does_nothing(cx: &mut TestAppContext) {
    main(cx);
    let panel = cx.add_window(Panel::empty);
    let take = |panel: &mut Panel, items: Vec<Item>, now, cx: &gpui::App| {
        panel.take(items, now, cx);
    };
    let now = Instant::now();
    panel
        .update(cx, |panel, window, cx| {
            panel.refresh(now, cx);
            let items = samples(window.window_handle().window_id());
            take(panel, items, now, cx);
            assert_eq!(panel.position(), Some(0));
            // What it opened on takes a press only once it has been seen.
            assert!(!panel.takes_choice(now, cx));
        })
        .unwrap();
    let mut keys = VisualTestContext::from_window(panel.into(), cx);
    keys.simulate_keystrokes("down j up k up down");
    keys.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("1").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    panel
        .update(cx, |panel, _, cx| {
            assert_eq!(panel.position(), Some(1));
            assert!(panel.notice.is_none() && panel.done.is_none());
            // One the user went to can be answered at once.
            assert!(panel.takes_choice(now, cx));
            // When it goes away, the next one waiting takes its place.
            let mut items = panel.items.clone();
            items.remove(1);
            take(panel, items, now, cx);
            assert_eq!(
                panel.items[panel.position().unwrap()].row.workspace,
                "website"
            );
            take(panel, Vec::new(), now, cx);
            assert_eq!(panel.position(), None);
        })
        .unwrap();
}

#[test]
fn what_led_there_is_the_end_of_a_message_or_its_start_when_done() {
    let transcript = Transcript {
        entries: vec![Entry {
            id: EntryId(1),
            kind: EntryKind::Agent {
                text: "**Fixed** the test.\n\nIt raced\nthe clock.\n\n::next Commit it".into(),
            },
        }],
        ..Transcript::default()
    };
    assert_eq!(
        last_said(&transcript, true).as_deref(),
        Some("Fixed the test.")
    );
    assert_eq!(
        last_said(&transcript, false).as_deref(),
        Some("It raced the clock.")
    );
    assert_eq!(last_said(&Transcript::default(), true), None);
}

#[test]
fn an_empty_shortcut_takes_none() {
    let config: InboxConfig = toml::from_str("shortcut = \"\"").unwrap();
    assert_eq!(config.shortcut, "");
    let config: InboxConfig = toml::from_str("").unwrap();
    assert_eq!(config, InboxConfig::default());
}

/// The open panel on `p0`'s request, its answers held for a moment first.
fn holding(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<SheprdWindow>,
    Entity<SheprdWindow>,
    WindowHandle<Panel>,
) {
    let (window, view) = main(cx);
    view.update(cx, |view, _| {
        attach(view, "p0", Surface::Herdr, vec![permission(4)]);
        view.config.inbox.undo_ms = 1500;
    });
    let panel = open(cx);
    (window, view, panel)
}

fn wait(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

fn answers(
    window: WindowHandle<SheprdWindow>,
    view: &Entity<SheprdWindow>,
    cx: &mut TestAppContext,
) -> usize {
    let mut main = VisualTestContext::from_window(window.into(), cx);
    sent(view, &mut main, "p0").len()
}

#[gpui::test]
fn escape_takes_the_answer_back_then_closes(cx: &mut TestAppContext) {
    let (window, view, panel) = holding(cx);
    let mut keys = VisualTestContext::from_window(panel.into(), cx);
    keys.simulate_keystrokes("1");
    keys.run_until_parked();
    assert!(keys.debug_bounds("inbox-undo").is_some());
    wait(cx, 1000);
    // It waits with the agent it is for, not the next one.
    assert_eq!(pane(&panel, cx), "p0");
    let mut keys = VisualTestContext::from_window(panel.into(), cx);
    keys.simulate_keystrokes("escape");
    assert_eq!(pane(&panel, cx), "p0");
    panel
        .update(cx, |panel, _, cx| {
            assert!(panel.done.is_none() && panel.notice.is_none());
            // A second press must not pick what replaced Undo.
            let now = Instant::now();
            assert!(!panel.takes_choice(now, cx));
            assert!(panel.takes_choice(now + ARRIVING, cx));
        })
        .unwrap();
    wait(cx, 3000);
    assert_eq!(answers(window, &view, cx), 0);
    assert!(shown(cx).is_some());
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(shown(cx).is_none());
}

#[gpui::test]
fn the_undo_button_takes_the_answer_back(cx: &mut TestAppContext) {
    let (window, view, panel) = holding(cx);
    let mut panel_cx = VisualTestContext::from_window(panel.into(), cx);
    panel_cx.simulate_keystrokes("2");
    panel_cx.run_until_parked();
    let undo = panel_cx.debug_bounds("inbox-undo").unwrap().center();
    panel_cx.simulate_click(undo, Default::default());
    panel_cx.run_until_parked();
    assert!(panel_cx.debug_bounds("inbox-undo").is_none());
    wait(cx, 3000);
    assert_eq!(answers(window, &view, cx), 0);
}

#[gpui::test]
fn escape_takes_back_an_answer_the_user_moved_on_from(cx: &mut TestAppContext) {
    let (window, view, panel) = holding(cx);
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1 down");
    assert_eq!(pane(&panel, cx), "p1");
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("escape");
    assert_eq!(pane(&panel, cx), "p0");
    wait(cx, 3000);
    assert_eq!(answers(window, &view, cx), 0);
}

#[gpui::test]
fn an_answer_goes_out_though_the_panel_closed(cx: &mut TestAppContext) {
    let (window, view, _) = holding(cx);
    let panel = shown(cx).unwrap();
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1");
    cx.update(super::toggle);
    cx.run_until_parked();
    assert!(shown(cx).is_none());
    assert_eq!(answers(window, &view, cx), 0);
    wait(cx, 1600);
    assert_eq!(answers(window, &view, cx), 1);
}

#[gpui::test]
fn a_reopened_panel_stops_offering_undo_once_it_went_out(cx: &mut TestAppContext) {
    let (window, view, _) = holding(cx);
    let panel = shown(cx).unwrap();
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1");
    cx.update(super::toggle);
    cx.run_until_parked();
    // Opened again, it holds no answer of its own: the outbox does. It
    // comes up on the next agent, so go back to the answered one.
    let panel = open(cx);
    let mut keys = VisualTestContext::from_window(panel.into(), cx);
    keys.simulate_keystrokes("up");
    keys.run_until_parked();
    assert_eq!(pane(&panel, cx), "p0");
    let mut keys = VisualTestContext::from_window(panel.into(), cx);
    assert!(keys.debug_bounds("inbox-undo").is_some());
    // Past the moment, and the panel's next read after it.
    wait(cx, 1800);
    assert_eq!(answers(window, &view, cx), 1);
    // The chat has not taken it yet, so nothing else changed.
    let mut keys = VisualTestContext::from_window(panel.into(), cx);
    keys.run_until_parked();
    assert!(keys.debug_bounds("inbox-undo").is_none());
    assert!(keys.debug_bounds("inbox-sent").is_some());
}

#[gpui::test]
fn closing_its_window_or_quitting_sends_nothing(cx: &mut TestAppContext) {
    let (window, view, panel) = holding(cx);
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1");
    let request = panel
        .update(cx, |panel, _, _| {
            match &panel.done.as_ref().unwrap().item.kind {
                Kind::Asks(request) => request.clone(),
                other => panic!("{other:?}"),
            }
        })
        .unwrap();
    let weak = view.downgrade();
    drop(view);
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    wait(cx, 3000);
    // The window's chats went with it, and nothing waits to be sent.
    assert!(weak.upgrade().is_none());
    cx.update(|cx| {
        assert!(Outbox::given(&request, cx).is_none());
        assert!(Outbox::undo(None, cx).is_none());
    });
}

#[gpui::test]
fn an_agent_that_moved_on_is_told_apart_from_an_undo(cx: &mut TestAppContext) {
    let (window, view, panel) = holding(cx);
    VisualTestContext::from_window(panel.into(), cx).simulate_keystrokes("1");
    view.update(cx, |view, _| {
        ask(view, "p0", Cursor::new_epoch(), vec![permission(9)]);
    });
    wait(cx, 400);
    assert_eq!(pane(&panel, cx), "p0");
    panel
        .update(cx, |panel, _, _| {
            assert!(panel.done.is_none());
            assert!(panel.notice.is_some());
        })
        .unwrap();
    wait(cx, 3000);
    assert_eq!(answers(window, &view, cx), 0);
}
