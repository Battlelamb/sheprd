//! The last day's credit as bars at the end of the composer's credit line:
//! they sit inside the line in every layout, after its text.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::config::ChatLayoutMode;
use gpui::TestAppContext;
use sheprd_chat_protocol::{Choice, ConfigOption, OptionCategory, OptionKind};
use sheprd_client::ConnectTarget;
use sheprd_traces::{
    credit::{
        PlanRead,
        estimate::{Reply, estimate},
    },
    usage::{Speed, Tokens},
};

const HOUR: i64 = 60 * 60 * 1000;

fn idle() -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Hi.")];
    transcript.options = vec![ConfigOption {
        id: "model".into(),
        category: OptionCategory::Model,
        name: "model".into(),
        description: None,
        kind: OptionKind::Select {
            choices: vec![Choice {
                id: "opus".into(),
                name: "Opus".into(),
                description: None,
                group: None,
            }],
            current: "opus".into(),
        },
    }];
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

/// Opus work spread over the day, with plan reads through the last hour.
fn learned(now: i64) -> sheprd_traces::credit::estimate::Estimate {
    let replies: Vec<Reply> = (0..40)
        .map(|n| Reply {
            at: now - 20 * HOUR + n * 30 * 60_000,
            session: "s1".into(),
            model: "claude-opus-5-5".into(),
            speed: Speed::Standard,
            tokens: Tokens {
                input: 1_000,
                output: 2_000,
                ..Tokens::default()
            },
        })
        .collect();
    let reads: Vec<PlanRead> = (0..=6)
        .map(|n| PlanRead {
            at: now - HOUR - 60_000 + n * 10 * 60_000,
            host: "local".into(),
            provider: "claude".into(),
            account: None,
            window: "session".into(),
            used: n as f64,
            resets_at: Some(now + 3 * HOUR),
            length_s: None,
        })
        .collect();
    estimate(&reads, &[], &replies, now)
}

#[gpui::test]
fn the_day_bars_end_the_credit_line_in_every_layout(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    cx.update(|_, cx| crate::usage::credit::set(learned(500 * HOUR), cx));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    for &mode in ChatLayoutMode::ALL {
        view.update(cx, |view, cx| {
            view.set_chat_layout_with(mode, |_| Ok(()), cx);
        });
        cx.run_until_parked();
        let line = cx.debug_bounds("chat-credit").expect("the credit line");
        let day = cx.debug_bounds("chat-credit-day").expect("the day's bars");
        let bars = cx.debug_bounds("chat-credit-day-bars").unwrap();
        assert!(
            day.left() >= line.left() && day.right() <= line.right(),
            "{mode:?}: the bars stay inside the line ({day:?} in {line:?})"
        );
        assert!(
            // Up to the line's own 4 px inset.
            line.right() - day.right() <= gpui::px(5.),
            "{mode:?}: the bars end the line ({day:?} in {line:?})"
        );
        assert!(
            (bars.center().y - line.center().y).abs() <= gpui::px(2.),
            "{mode:?}: the bars sit on the line"
        );
        assert_eq!(bars.size.width, gpui::px(24. * 5.), "{mode:?}");
        // On the newest bar, and in the pixel between two bars, which
        // belongs to the one before it. Older bars may be clipped when the
        // line is short of room.
        for x in [3., 5.5] {
            let at = gpui::point(bars.right() - gpui::px(x), bars.center().y);
            cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
            cx.run_until_parked();
            assert!(
                cx.debug_bounds("chat-credit-day-hovered").is_some(),
                "{mode:?}: hovering {x} px from the bars' end names its hour"
            );
        }
        cx.simulate_mouse_move(line.origin, None, gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("chat-credit-day-hovered").is_none(),
            "{mode:?}: leaving the bars brings the total back"
        );
    }
}

#[gpui::test]
fn in_a_narrow_chat_the_day_bars_give_way_to_the_credit_text(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    cx.update(|_, cx| crate::usage::credit::set(learned(500 * HOUR), cx));
    cx.simulate_resize(gpui::size(gpui::px(520.), gpui::px(700.)));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    for &mode in ChatLayoutMode::ALL {
        view.update(cx, |view, cx| {
            view.set_chat_layout_with(mode, |_| Ok(()), cx);
        });
        cx.run_until_parked();
        let line = cx.debug_bounds("chat-credit").expect("the credit line");
        let slot = cx
            .debug_bounds("chat-credit-day-slot")
            .expect("the bars' slot");
        let day = cx.debug_bounds("chat-credit-day").unwrap();
        assert!(
            slot.left() >= line.left() && slot.right() <= line.right(),
            "{mode:?}: the slot stays inside the line ({slot:?} in {line:?})"
        );
        assert!(
            slot.size.width < day.size.width,
            "{mode:?}: the bars are clipped in a narrow chat ({slot:?}, {day:?})"
        );
    }
}

#[gpui::test]
fn unsupported_provider_still_renders_credit_line_and_day_bars(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut transcript = Transcript::new("Muse");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Hi.")];
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let _stream = attach_with(&view, &program, snapshot, cx);
    poll(&view, &program, cx);
    cx.update(|_, cx| crate::usage::credit::set(estimate(&[], &[], &[], 500 * HOUR), cx));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let line = cx.debug_bounds("chat-credit").expect("the credit line");
    let day = cx.debug_bounds("chat-credit-day").expect("the day's bars");
    let bars = cx.debug_bounds("chat-credit-day-bars").unwrap();
    assert!(day.left() >= line.left() && day.right() <= line.right());
    assert_eq!(bars.size.width, gpui::px(24. * 5.));
}
