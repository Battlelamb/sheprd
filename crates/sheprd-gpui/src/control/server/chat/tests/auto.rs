use super::*;
use crate::control::protocol::app::Switch;

fn auto(switch: Switch, pane: &str, cx: &mut App) -> Response {
    serve(
        call(ChatOp::Auto {
            switch,
            pane: Some(pane.into()),
        }),
        cx,
    )
}

#[gpui::test]
fn chat_auto_turns_on_and_off_and_reports_its_band(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    switch::attach_gemini_pane(&view, cx);
    cx.cx.update(|cx| {
        assert_eq!(
            code(&auto(Switch::On, "missing", cx)),
            Some(ErrorCode::NotFound)
        );
        let Response::Chat {
            reply: Reply::Auto { on, status, .. },
        } = auto(Switch::On, "p1", cx)
        else {
            panic!("expected Auto's state");
        };
        assert!(on);
        assert!(status.is_some());
        let Response::Chat {
            reply: Reply::Auto { on, status, .. },
        } = auto(Switch::Toggle, "p1", cx)
        else {
            panic!("expected Auto's state");
        };
        assert!(!on);
        assert_eq!(status, None);
    });
}

#[gpui::test]
fn a_chats_own_agent_cannot_turn_its_auto_on(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    switch::attach_gemini_pane(&view, cx);
    cx.cx.update(|cx| {
        let own = |switch| Call {
            caller: Caller {
                pane_id: Some("p1".into()),
                ..Caller::default()
            },
            op: ChatOp::Auto {
                switch,
                pane: Some("p1".into()),
            },
        };
        assert_eq!(
            code(&serve(own(Switch::On), cx)),
            Some(ErrorCode::Unsupported)
        );
        // Off from its own agent is fine, and a repeated On keeps the state.
        assert!(matches!(auto(Switch::On, "p1", cx), Response::Chat { .. }));
        assert!(matches!(
            serve(own(Switch::Off), cx),
            Response::Chat {
                reply: Reply::Auto { on: false, .. }
            }
        ));
    });
}
