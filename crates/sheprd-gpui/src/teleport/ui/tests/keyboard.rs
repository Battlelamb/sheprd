//! Exercise the rendered viewports as well as the keyboard cursor.
use super::*;

fn show(
    cx: &mut TestAppContext,
    teleport: Teleport,
) -> (Entity<SheprdWindow>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.simulate_resize(size(px(1200.), px(900.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.menu.page = Some(Page::Teleport);
            view.teleport = Some(teleport);
            window.focus(&view.menu.focus, cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
    (view, cx)
}

fn assert_visible(cx: &mut VisualTestContext, viewport: &'static str, row: &'static str) {
    cx.run_until_parked();
    let bounds = cx.debug_bounds(viewport).unwrap();
    let item = cx.debug_bounds(row).unwrap();
    assert!(
        item.size.height > px(0.) && item.top() >= bounds.top() && item.bottom() <= bounds.bottom(),
        "{row} {item:?} outside {viewport} {bounds:?}"
    );
}

#[gpui::test]
fn arrows_reveal_the_selected_project_in_both_directions(cx: &mut TestAppContext) {
    let mut teleport = Teleport::start(source(), "feature".into(), Vec::new());
    teleport.stage = Stage::Projects(vec![candidate(); 20]);
    let (view, cx) = show(cx, teleport);
    cx.simulate_keystrokes("up");
    assert_visible(cx, "teleport-body", "teleport-project-19");
    cx.update(|_, cx| assert_eq!(view.read(cx).teleport.as_ref().unwrap().selected, Some(19)));
    cx.simulate_keystrokes("down");
    assert_visible(cx, "teleport-body", "teleport-project-0");
}

#[gpui::test]
fn scan_and_check_files_without_activating_the_move(cx: &mut TestAppContext) {
    let mut teleport = Teleport::start(source(), "feature".into(), Vec::new());
    let mut review = review(GitHubAccess::Unavailable);
    let checkout = tempfile::tempdir().unwrap();
    review.checkout = checkout.path().display().to_string();
    teleport.stage = Stage::Ready(candidate(), Box::new(review));
    let (view, cx) = show(cx, teleport);
    cx.simulate_keystrokes("down");
    assert_visible(cx, "teleport-body", "teleport-scan");
    cx.simulate_keystrokes("space");
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let teleport = view.teleport.as_mut().unwrap();
            assert!(matches!(teleport.scan, Scan::Pending));
            assert!(!teleport.can_confirm());
            // Substitute a deterministic result in place of the local worker.
            teleport.cancelled.store(true, Ordering::Release);
            let (sender, events) = mpsc::channel();
            teleport.events = events;
            let files = (0..20)
                .map(|i| {
                    serde_json::json!({
                        "path": format!(".env.{i}"), "size": 42, "stamp": [1,2,3,4]
                    })
                })
                .collect::<Vec<_>>();
            sender
                .send(Event::Scanned(Ok(serde_json::from_value(
                    serde_json::json!({
                        "files": files, "truncated": false
                    }),
                )
                .unwrap())))
                .unwrap();
            assert!(teleport.poll().0);
            assert!(!teleport.includes_files());
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("up");
    assert_visible(cx, "teleport-body", "teleport-files");
    assert_visible(cx, "teleport-files", "teleport-file-19");
    cx.simulate_keystrokes("space enter");
    cx.update(|_, cx| {
        let teleport = view.read(cx).teleport.as_ref().unwrap();
        let Stage::Ready(_, review) = &teleport.stage else {
            panic!("unexpected move")
        };
        assert!(review.ignored.entries()[19].selected());
        assert!(teleport.needs_focus());
    });
    cx.simulate_keystrokes("f6");
    cx.update(|window, cx| {
        let menu = &view.read(cx).menu.focus;
        assert!(menu.contains_focused(window, cx));
        assert!(!menu.is_focused(window));
    });
    cx.simulate_keystrokes("down space");
    assert_visible(cx, "teleport-files", "teleport-file-0");
    cx.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.menu.focus.is_focused(window));
        let Stage::Ready(_, review) = &view.teleport.as_ref().unwrap().stage else {
            panic!("unexpected move")
        };
        assert!(review.ignored.entries()[0].selected());
    });
    cx.simulate_keystrokes("backspace");
    cx.update(|_, cx| {
        let teleport = view.read(cx).teleport.as_ref().unwrap();
        assert!(matches!(teleport.stage, Stage::Choosing));
        assert!(teleport.selected.is_none());
        assert!(!teleport.includes_files());
    });
}
