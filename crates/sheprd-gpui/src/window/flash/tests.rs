use super::*;
use crate::sidebar::layout_tests::fixture_window;
use gpui::TestAppContext;

#[gpui::test]
fn a_flash_fades_in_takes_new_text_in_place_and_fades_out(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update(cx, |view, cx| {
        assert!(view.flash_shown().is_none());
        view.show_flash(Flash::success("copied"), cx);
        let (_, shown) = view.flash_shown().expect("a flash shows");
        assert!(shown < 1., "{shown}");
        assert!(view.flash_moving());

        // A second gesture answered while one is up does not fade again.
        let since = view.flash_motion.since;
        view.show_flash(Flash::warning("nothing to copy"), cx);
        assert_eq!(view.flash_motion.since, since);

        let expires = view.flash.as_ref().map(|(_, expires)| *expires);
        assert!(view.tick_flash(expires.unwrap_or_else(Instant::now)));
        assert!(view.flash.is_none());
        let (flash, shown) = view.flash_shown().expect("it fades out");
        assert_eq!(flash.text, "nothing to copy");
        assert!(shown > 0.9, "{shown}");
        assert!(view.flash_moving());

        // A new one cancels the fading copy.
        view.show_flash(Flash::hint("try this"), cx);
        assert!(view.flash_motion.leaving.is_none());
    });
}

#[gpui::test]
fn an_editor_tab_draws_the_flash_overlay_without_a_browser_toolbar(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.simulate_resize(gpui::size(px(1000.), px(640.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            let (scope, workspace) = view.browser_key().expect("focused workspace");
            let tab = crate::browser::Store::update(cx, |store| {
                store.open_editor_tab(scope, &workspace, crate::browser::Editor::VsCode, None)
            })
            .expect("editor tab");
            view.show_browser_tab(tab, window, cx);
            view.show_flash(Flash::warning("cannot mirror"), cx);
        });
    });
    cx.update(|window, cx| {
        window.refresh();
        let _ = cx.update_window(window.window_handle(), |_, window, cx| {
            let _ = window.draw(cx);
        });
    });
    assert!(
        cx.debug_bounds("flash").is_some(),
        "flash must paint over embedded editor tabs"
    );
}

/// A sticky flash outlasts its time and leaves only when closed or replaced.
#[gpui::test]
fn a_sticky_flash_stays_until_closed_or_replaced(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update(cx, |view, cx| {
        view.show_flash(Flash::warning("full").sticky(), cx);
        let later = Instant::now() + Duration::from_secs(60);
        assert!(!view.tick_flash(later), "it outlasts its time");
        assert!(view.flash.is_some());

        view.show_flash(Flash::success("copied"), cx);
        assert!(view.tick_flash(later), "a newer flash replaces it");

        view.show_flash(Flash::warning("full").sticky(), cx);
        view.dismiss_flash(cx);
        assert!(view.flash.is_none());
        let (flash, _) = view.flash_shown().expect("it fades out");
        assert!(flash.sticky);
    });
}

/// The refusal for a full host says so and stays; one for a long folder
/// path names that instead of the workspace count.
#[gpui::test]
fn workspace_refusals_say_why_and_stay(_cx: &mut TestAppContext) {
    use crate::browser::Refused;
    use crate::core_terminals::refused_workspace;
    let full = refused_workspace(Refused::HostFull);
    assert!(full.sticky);
    assert!(full.text.contains("64"), "{}", full.text);
    let long = refused_workspace(Refused::FolderTooLong);
    assert!(long.sticky);
    assert_ne!(long.text, full.text);
    assert!(!long.text.contains("64"), "{}", long.text);
}

/// A page's toolbar has one short line for a flash, so a sticky one shows
/// in a bar under it instead, with its close button.
#[gpui::test]
fn a_sticky_flash_on_a_page_can_be_closed(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.simulate_resize(gpui::size(px(1000.), px(640.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            let (scope, workspace) = view.browser_key().expect("focused workspace");
            let tab = crate::browser::Store::update(cx, |store| {
                store.open(scope, &workspace, None, None)
            })
            .expect("page tab");
            view.show_browser_tab(tab, window, cx);
            view.show_flash(Flash::warning("full").sticky(), cx);
        });
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            let _ = cx.update_window(window.window_handle(), |_, window, cx| {
                let _ = window.draw(cx);
            });
        });
    };
    draw(cx);
    assert!(cx.debug_bounds("flash-dismiss").is_some());
    view.update(cx, |view, cx| view.show_flash(Flash::warning("brief"), cx));
    draw(cx);
    assert!(
        cx.debug_bounds("flash-dismiss").is_none(),
        "a brief flash stays in the toolbar line"
    );
}

#[gpui::test]
fn hovering_a_flash_pauses_expiry_and_resumes_with_grace(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update(cx, |view, cx| {
        let flash = Flash::success("Pulled main")
            .with_detail("herdr-gpui")
            .with_icon("icons/git-branch.svg");
        assert_eq!(flash.icon_path(), "icons/git-branch.svg");
        assert_eq!(flash.inline_text(), "Pulled main · herdr-gpui");
        assert_eq!(flash.duration(), DETAIL_DURATION);

        view.show_flash(flash, cx);
        let start = Instant::now();
        view.set_flash_hovered(true, start);
        assert!(
            !view.tick_flash(start + Duration::from_secs(30)),
            "a hovered flash must not expire"
        );
        assert!(view.flash.is_some());

        let left = start + Duration::from_secs(30);
        view.set_flash_hovered(false, left);
        assert!(
            !view.tick_flash(left + Duration::from_millis(500)),
            "unhovering keeps remaining time / grace"
        );
        let expires = view
            .flash
            .as_ref()
            .map(|(_, expires)| *expires)
            .expect("active flash");
        assert!(view.tick_flash(expires));
        assert!(view.flash.is_none());
    });
}

#[gpui::test]
fn pointer_hover_replacement_leave_and_click_drive_the_flash_capsule(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.simulate_resize(gpui::size(px(1000.), px(640.)));
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            let _ = cx.update_window(window.window_handle(), |_, window, cx| {
                let _ = window.draw(cx);
            });
        });
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            let (scope, workspace) = view.browser_key().expect("focused workspace");
            let tab = crate::browser::Store::update(cx, |store| {
                store.open_editor_tab(scope, &workspace, crate::browser::Editor::VsCode, None)
            })
            .expect("editor tab");
            view.show_browser_tab(tab, window, cx);
            view.show_flash(
                Flash::success("Pulled main")
                    .with_detail("herdr-gpui")
                    .with_icon("icons/git-branch.svg"),
                cx,
            );
        });
    });
    draw(cx);

    let capsule = cx.debug_bounds("flash").expect("rendered flash capsule");
    assert!(cx.debug_bounds("flash-icon").is_some());
    assert!(cx.debug_bounds("flash-detail").is_some());

    // Moving the pointer onto the capsule pauses expiry.
    cx.simulate_mouse_move(capsule.center(), None, gpui::Modifiers::default());
    draw(cx);
    view.update(cx, |view, _| {
        assert!(view.flash_motion.hovered);
        assert!(
            !view.tick_flash(Instant::now() + Duration::from_secs(30)),
            "a hovered capsule must not expire"
        );
        assert!(view.flash.is_some());
    });

    // Replacing the flash in place while hovered keeps it paused.
    view.update(cx, |view, cx| {
        view.show_flash(
            Flash::success("Pulled 2 branches")
                .with_detail("herdr-gpui · main, feat")
                .with_icon("icons/git-branch.svg"),
            cx,
        );
        assert!(view.flash_motion.hovered);
        assert!(
            !view.tick_flash(Instant::now() + Duration::from_secs(30)),
            "a replacement flash stays paused while the pointer remains over it"
        );
    });
    draw(cx);

    // Moving the pointer away resumes expiry with the remaining duration/grace.
    let outside = gpui::point(px(10.), px(10.));
    assert!(!capsule.contains(&outside));
    cx.simulate_mouse_move(outside, None, gpui::Modifiers::default());
    draw(cx);
    view.update(cx, |view, _| {
        assert!(!view.flash_motion.hovered);
        let expires = view
            .flash
            .as_ref()
            .map(|(_, expires)| *expires)
            .expect("active flash");
        assert!(view.tick_flash(expires));
        assert!(view.flash.is_none());
    });

    // Clicking a transient capsule dismisses it immediately into its fade-out.
    view.update(cx, |view, cx| {
        view.show_flash(Flash::success("Copied"), cx);
    });
    draw(cx);
    let capsule = cx.debug_bounds("flash").expect("rendered flash capsule");
    cx.simulate_click(capsule.center(), gpui::Modifiers::default());
    view.update(cx, |view, _| {
        assert!(
            view.flash.is_none(),
            "clicking a transient flash dismisses it"
        );
        let (leaving, _) = view.flash_shown().expect("dismissed flash fades out");
        assert_eq!(leaving.text, "Copied");
    });
}
