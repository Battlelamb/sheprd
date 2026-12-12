use super::*;
use sheprd_mods::Node;
use std::time::{Duration, Instant};

const COUNTER: &str = r#"local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { count = 0 } end,
  update = function(state, msg)
    if msg == "add" then state.count += 1 end
    if msg == "pick" then return state, { sheprd.send("Picked " .. state.count, { count = state.count }), sheprd.send("Again") } end
    if msg == "quit" then return state, { sheprd.run("new_window") } end
    if msg == "boom" then error("boom") end
    return state
  end,
  view = function(state)
    return ui.row { ui.text("count " .. state.count), ui.button { label = "Add", msg = "add" } }
  end,
}
"#;

fn key(part: usize) -> Key {
    (EntryId(1), part)
}

/// Polls until the component at `key` stops starting, or fails the test
/// after a few seconds.
fn settle(components: &mut Components, key: Key) -> (Shown, Vec<String>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut results = Vec::new();
    loop {
        let (_, sent) = components.poll();
        results.extend(sent);
        let slots = components.slots.borrow();
        let shown = slots.get(&key).map(|slot| slot.shown.clone());
        drop(slots);
        match shown {
            Some(Shown::Starting) | None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Some(shown) => return (shown, results),
            None => panic!("no component at {key:?}"),
        }
    }
}

/// Sends `msg` and waits for the component's next view.
fn message(components: &mut Components, key: Key, msg: &str) -> (Shown, Vec<String>) {
    components.slots.get_mut().get_mut(&key).unwrap().shown = Shown::Starting;
    components.send(key, Data::String(msg.into()));
    settle(components, key)
}

fn text_of(shown: &Shown) -> String {
    let Shown::Drawn(Some(Node::Row(row))) = shown else {
        panic!("a row, got {shown:?}");
    };
    let Node::Text(text) = &row.children[0] else {
        panic!("text first, got {:?}", row.children[0]);
    };
    text.text.clone()
}

#[test]
fn a_component_draws_takes_messages_and_sends_results_for_the_message_box() {
    let mut components = Components::default();
    let source: Arc<str> = COUNTER.into();
    assert!(matches!(components.show(key(0), &source), Shown::Starting));
    let (shown, _) = settle(&mut components, key(0));
    assert_eq!(text_of(&shown), "count 0");
    let (shown, _) = message(&mut components, key(0), "add");
    assert_eq!(text_of(&shown), "count 1");

    let (shown, sent) = message(&mut components, key(0), "pick");
    assert_eq!(text_of(&shown), "count 1");
    assert_eq!(
        sent,
        ["The component sent a result: \"Picked 1\"\n```json\n{\"count\":1}\n```"]
    );
    let (shown, sent) = message(&mut components, key(0), "quit");
    assert_eq!(text_of(&shown), "count 1", "app commands do nothing");
    assert!(sent.is_empty());

    let (shown, _) = message(&mut components, key(0), "boom");
    let Shown::Failed(error) = shown else {
        panic!("a failed update shows, got {shown:?}");
    };
    assert!(error.contains("boom"), "{error}");
    components.restart(key(0));
    let (shown, _) = settle(&mut components, key(0));
    assert_eq!(text_of(&shown), "count 0", "running again starts over");
}

#[test]
fn a_component_that_does_not_load_or_loops_reports_why() {
    let mut components = Components::default();
    let broken: Arc<str> = "return 1".into();
    components.show(key(0), &broken);
    assert!(matches!(
        settle(&mut components, key(0)).0,
        Shown::Failed(_)
    ));
    let spins: Arc<str> = "while true do end".into();
    components.show(key(1), &spins);
    let Shown::Failed(error) = settle(&mut components, key(1)).0 else {
        panic!("an endless loop is stopped");
    };
    assert!(!error.is_empty());
}

#[test]
fn a_new_source_in_place_starts_again_and_retain_forgets_the_old() {
    let mut components = Components::default();
    let first: Arc<str> = COUNTER.into();
    components.show(key(0), &first);
    settle(&mut components, key(0));
    message(&mut components, key(0), "add");
    let second: Arc<str> = COUNTER.replace("\"count \"", "\"total \"").into();
    assert!(matches!(components.show(key(0), &second), Shown::Starting));
    assert_eq!(text_of(&settle(&mut components, key(0)).0), "total 0");
    components.retain(|_, source| source == &*first);
    assert!(components.slots.borrow().is_empty());
}

#[test]
fn a_component_the_chat_stops_showing_stops_running() {
    let mut components = Components::default();
    let source: Arc<str> = COUNTER.into();
    components.show(key(0), &source);
    settle(&mut components, key(0));
    components.retain(|_, _| false);
    // Its slot is gone and the worker dropped it: a message reaches nothing,
    // and showing it again starts over.
    components.send(key(0), Data::String("add".into()));
    components.show(key(0), &source);
    assert_eq!(text_of(&settle(&mut components, key(0)).0), "count 0");
}

#[test]
fn results_are_one_line_summaries_and_bounded_json() {
    let big = Data::String("x".repeat(MAX_DATA));
    assert_eq!(
        sent_text("Big", &big),
        "The component sent a result: \"Big\"\n(Its data, over 8 KB as JSON, was left out.)"
    );
    assert_eq!(
        sent_text("Line\nbreak\u{1b}[2J", &Data::Nil),
        "The component sent a result: \"Line break [2J\""
    );
    assert_eq!(
        sent_text("", &Data::String("```".into())),
        "The component sent a result\n````json\n\"```\"\n````"
    );
}

#[test]
fn the_documented_example_runs_and_sends() {
    let docs = include_str!("../../../../../../docs/rich-chat.md").replace("\r\n", "\n");
    let start = docs.find("```sheprd-luau\n").unwrap() + "```sheprd-luau\n".len();
    let source: Arc<str> = docs[start..][..docs[start..].find("\n```").unwrap()].into();
    let mut components = Components::default();
    components.show(key(0), &source);
    let Shown::Drawn(Some(_)) = settle(&mut components, key(0)).0 else {
        panic!("the example draws");
    };
    message(&mut components, key(0), "B");
    let (_, sent) = message(&mut components, key(0), "send");
    assert_eq!(sent, ["The component sent a result: \"Picked B\""]);
}

#[test]
fn a_reload_ignores_what_the_earlier_run_still_reports() {
    let mut components = Components::default();
    let source: Arc<str> = COUNTER.into();
    components.show(key(0), &source);
    settle(&mut components, key(0));
    // The old run's view and result arrive after the restart was asked for.
    components.send(key(0), Data::String("add".into()));
    components.send(key(0), Data::String("pick".into()));
    components.restart(key(0));
    let (shown, sent) = settle(&mut components, key(0));
    assert_eq!(text_of(&shown), "count 0");
    assert!(sent.is_empty(), "{sent:?}");
    std::thread::sleep(Duration::from_millis(50));
    let (_, sent) = components.poll();
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(text_of(&settle(&mut components, key(0)).0), "count 0");
}

#[test]
fn only_a_click_sends_a_result_not_a_timer() {
    let ticking: Arc<str> = r#"local ui = require("@sheprd/ui")
return sheprd.mod {
  update = function(state, msg)
    if msg == "start" then return state, { sheprd.timer(1, "tick") } end
    state.ticked = true
    return state, { sheprd.send("tick") }
  end,
  view = function(state) return ui.text(state.ticked and "ticked" or "idle") end,
}"#
    .into();
    let mut components = Components::default();
    components.show(key(0), &ticking);
    settle(&mut components, key(0));
    message(&mut components, key(0), "start");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut sent = Vec::new();
    loop {
        let (_, more) = components.poll();
        sent.extend(more);
        let ticked = matches!(
            &components.slots.borrow()[&key(0)].shown,
            Shown::Drawn(Some(Node::Text(text))) if text.text == "ticked"
        );
        if ticked {
            break;
        }
        assert!(Instant::now() < deadline, "the timer never fired");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(sent.is_empty(), "a timer's send is dropped: {sent:?}");
}

#[test]
fn chat_components_run_under_tighter_budgets_than_user_mods() {
    let chat = sheprd_mods::Component::limits();
    let mods = sheprd_mods::Limits::default();
    assert!(chat.luau.interrupts < mods.luau.interrupts);
    assert!(chat.luau.memory < mods.luau.memory);
    assert!(chat.nodes < mods.nodes);
    const { assert!(worker::MAX_TIMERS == 1) };
    const { assert!(worker::MAX_RUNNING <= 16) };
}
