//! The larger elements in an agent's component: they draw in each look, and
//! a table's rows, a select, a slider, tabs, and a field reach its `update`.

use super::{
    luau::{composer, said, until},
    overlay::{attach_with, open, poll},
    *,
};
use gpui::{EntityInputHandler, Modifiers, TestAppContext, VisualTestContext, px};
use sheprd_client::ConnectTarget;

const KIT: &str = r##"```sheprd-luau
local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { tab = "List", how = "Merge", count = 2, note = "", picked = false } end,
  update = function(state, msg)
    if msg == "row" then state.picked = not state.picked
    elseif msg == "go" then
      return state, { sheprd.send(table.concat({ state.tab, state.how, state.count,
        state.note, tostring(state.picked) }, "/")) }
    else state[msg.id] = msg.value end
    return state
  end,
  view = function(state)
    return ui.card { title = "Ready", icon = "pull-request", look = "LOOK",
      ui.row { ui.metric { value = 2, label = "ready", tone = "success" } },
      ui.table { columns = { "PR", { title = "CI", align = "end" } },
        rows = { { "#1", ui.badge { text = "ok", tone = "success" }, msg = "row", selected = state.picked } } },
      ui.chart { points = { { label = "a", value = 1 }, { label = "b", value = 3 } }, unit = "min" },
      ui.chart { kind = "column", points = { { label = "a", value = 0 } } },
      ui.chart { kind = "line", points = { { label = "a", value = 1 }, { label = "b", value = 3 } } },
      ui.diagram { source = "graph LR\n a --> b" },
      ui.code { text = "cargo test" },
      ui.tabs { id = "tab", value = state.tab, options = { "List", "Flow" } },
      ui.slider { id = "count", min = 1, max = 5, value = state.count },
      footer = {
        ui.input { id = "note", value = state.note, placeholder = "Note" },
        ui.select { id = "how", value = state.how, options = { "Merge", "Squash" } },
        ui.button { id = "kit-go", label = "Go", msg = "go", filled = true, tone = "accent" },
      },
    }
  end,
}
```"##;

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn every_look_draws_the_whole_kit(cx: &mut TestAppContext) {
    for (look, card) in [
        ("quiet", "kit-card-quiet"),
        ("card", "kit-card-card"),
        ("tiles", "kit-card-tiles"),
        ("instrument", "kit-card-instrument"),
    ] {
        let mut cx = cx.clone();
        let (view, _peer, cx) = open(&mut cx, ConnectTarget::Local);
        let program = Program::new();
        let _stream = attach_with(&view, &program, said(&KIT.replace("LOOK", look)), cx);
        until(&view, &program, cx, |cx| cx.debug_bounds(card).is_some());
        let frame = cx.debug_bounds(card).unwrap();
        for part in [
            "kit-table",
            "kit-code",
            "kit-chart",
            "kit-input-note",
            "kit-go",
        ] {
            let bounds = cx.debug_bounds(part).expect(part);
            assert!(bounds.size.width > px(20.), "{look}: {part} {bounds:?}");
            assert!(
                bounds.left() >= frame.left() && bounds.right() <= frame.right() + px(0.5),
                "{look}: {part} {bounds:?} in {frame:?}"
            );
        }
        #[cfg(feature = "diagram")]
        assert!(cx.debug_bounds("kit-diagram").is_some(), "{look}");
    }
}

#[gpui::test]
fn controls_carry_their_values_to_update(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, said(&KIT.replace("LOOK", "card")), cx);
    until(&view, &program, cx, |cx| {
        cx.debug_bounds("kit-go").is_some()
    });
    click("kit-tab-tab-1", cx);
    click("kit-slider-count-more", cx);
    click("kit-select-how", cx);
    assert!(cx.debug_bounds("kit-option-how-1").is_some());
    click("kit-option-how-1", cx);
    assert!(cx.debug_bounds("kit-option-how-1").is_none());
    click("kit-input-note", cx);
    cx.simulate_input("soon");
    cx.run_until_parked();
    // Typing goes to the field, not to the message box.
    assert_eq!(composer(&view, cx), "");
    click("kit-go", cx);
    until(&view, &program, cx, |cx| !composer(&view, cx).is_empty());
    assert_eq!(
        composer(&view, cx),
        "The component sent a result: \"Flow/Squash/3/soon/false\""
    );
}

/// A field that takes digits only, and one whose value is never drawn.
const DIGITS: &str = r##"```sheprd-luau
local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { port = "" } end,
  update = function(state, msg)
    if msg.id == "port" and not string.find(msg.value, "%D") then state.port = msg.value end
    return state
  end,
  view = function(state)
    return ui.column {
      ui.input { id = "port", value = state.port, placeholder = "Port" },
      ui.input { id = "free", placeholder = "Anything" },
    }
  end,
}
```"##;

#[gpui::test]
fn a_field_drops_an_edit_the_component_refuses(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, said(DIGITS), cx);
    until(&view, &program, cx, |cx| {
        cx.debug_bounds("kit-input-port").is_some()
    });
    let typed = |id: &'static str, cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| view.mods.kit.text(id, cx))
    };
    click("kit-input-port", cx);
    cx.simulate_input("80");
    until(&view, &program, cx, |cx| {
        let key = (EntryId(1), 0);
        view.read_with(cx, |view, _| {
            let pane = view.chats.panes().next().unwrap();
            pane.widgets.luau.answered(key)
        })
    });
    assert_eq!(typed("port", cx).as_deref(), Some("80"));
    // The component keeps "80", so what it draws does not change.
    cx.simulate_input("x");
    assert_eq!(typed("port", cx).as_deref(), Some("80x"));
    until(&view, &program, cx, |cx| {
        typed("port", cx).as_deref() == Some("80")
    });
    cx.simulate_input("8");
    until(&view, &program, cx, |cx| {
        typed("port", cx).as_deref() == Some("808")
    });
    // Without a value of its own, a field keeps what is typed.
    click("kit-input-free", cx);
    cx.simulate_input("hello");
    for _ in 0..20 {
        poll(&view, &program, cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(typed("free", cx).as_deref(), Some("hello"));
}

/// Committing the characters an input method already shows changes no text,
/// but the component still hears of them, so its answer does not erase them.
#[gpui::test]
fn a_field_keeps_text_committed_by_an_input_method(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, said(&KIT.replace("LOOK", "card")), cx);
    until(&view, &program, cx, |cx| {
        cx.debug_bounds("kit-go").is_some()
    });
    let settle = |cx: &mut VisualTestContext| {
        for _ in 0..20 {
            poll(&view, &program, cx);
            std::thread::sleep(Duration::from_millis(5));
        }
        view.read_with(cx, |view, cx| view.mods.kit.text("note", cx))
    };
    click("kit-input-note", cx);
    let field = view.read_with(cx, |view, _| view.mods.kit.entity("note").unwrap());
    // Either way an input method ends: by committing, or by unmarking.
    for (text, unmarks) in [("中文", false), ("中文日本", true)] {
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                let all = Some(0..field.text().encode_utf16().count());
                field.replace_and_mark_text_in_range(all, text, None, window, cx);
            });
        });
        // Still composing, so the drawn value leaves it alone.
        assert_eq!(settle(cx).as_deref(), Some(text));
        cx.update(|window, cx| {
            field.update(cx, |field, cx| match unmarks {
                true => field.unmark_text(window, cx),
                false => field.replace_text_in_range(None, text, window, cx),
            });
        });
        assert_eq!(settle(cx).as_deref(), Some(text));
    }
    click("kit-go", cx);
    until(&view, &program, cx, |cx| !composer(&view, cx).is_empty());
    assert_eq!(
        composer(&view, cx),
        "The component sent a result: \"List/Merge/2/中文日本/false\""
    );
}

#[gpui::test]
fn a_value_with_line_breaks_leaves_the_caret_alone(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let source = DIGITS.replace("value = state.port", r#"value = "8\n0""#);
    let _stream = attach_with(&view, &program, said(&source), cx);
    until(&view, &program, cx, |cx| {
        cx.debug_bounds("kit-input-port").is_some()
    });
    click("kit-input-port", cx);
    let field = view.read_with(cx, |view, _| view.mods.kit.entity("port").unwrap());
    // Back to the start, as with the Home key.
    field.update(cx, |field, cx| field.set_text_at("80", 0, cx));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let caret = cx.update(|window, cx| {
        field.update(cx, |field, cx| {
            assert_eq!(field.text(), "80");
            field.selected_text_range(false, window, cx).unwrap().range
        })
    });
    assert_eq!(caret, 0..0, "the field was set again as it was drawn");
}
