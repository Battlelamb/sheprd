use crate::control::protocol::{
    ErrorCode, Response,
    app::{Reply, UiOp},
};
use crate::settings_window::{catalog, guidance, tests::*};

/// The answer to `op` while Settings is open, which needs no wait.
fn apply(source: WeakEntity<SheprdWindow>, op: UiOp, cx: &mut App) -> Response {
    let answer = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = answer.clone();
    guidance::apply(
        source,
        op,
        move |response| drop(slot.replace(Some(response))),
        cx,
    );
    answer.take().unwrap()
}

#[gpui::test]
fn guidance_answers_once_settings_opens(cx: &mut TestAppContext) {
    let main = cx.add_window(crate::sidebar::layout_tests::fixture_window);
    let answer = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = answer.clone();
    cx.update(|cx| {
        let source = main.update(cx, |_, _, cx| cx.weak_entity()).unwrap();
        open_fixture(source.clone(), cx);
        guidance::apply(
            source,
            UiOp::Settings {
                page: Some("fonts".into()),
            },
            move |response| drop(slot.replace(Some(response))),
            cx,
        );
    });
    assert!(answer.borrow().is_none());
    cx.run_until_parked();
    assert!(matches!(answer.take(), Some(Response::Done { .. })));
    cx.update(|cx| {
        let settings = cx.global::<SettingsWindowHandle>().window.unwrap();
        let section = settings.read_with(cx, |view, _| view.section).unwrap();
        assert_eq!(section, Section::Fonts);
    });
}

#[gpui::test]
fn a_clear_made_while_settings_opens_is_not_undone(cx: &mut TestAppContext) {
    let main = cx.add_window(crate::sidebar::layout_tests::fixture_window);
    let answers = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    cx.update(|cx| {
        let source = main.update(cx, |_, _, cx| cx.weak_entity()).unwrap();
        let highlight = UiOp::Guide {
            text: Some("This controls indentation".into()),
            highlight: Some("sidebar-indent".into()),
        };
        let clear = UiOp::Guide {
            text: None,
            highlight: None,
        };
        for (op, name) in [(highlight, "highlight"), (clear, "clear")] {
            let answers = answers.clone();
            guidance::apply(
                source.clone(),
                op,
                move |response| answers.borrow_mut().push((name, response)),
                cx,
            );
        }
    });
    cx.run_until_parked();
    let names: Vec<_> = answers.borrow().iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["highlight", "clear"]);
    let guide = main
        .read_with(cx, |view, _| view.agent_guidance.clone())
        .unwrap();
    cx.update(|cx| {
        // Cleared last: no highlight, and the banner hidden.
        assert!(guide.read(cx).target.is_none());
        assert_eq!(guide.read(cx).shown(), 0.);
    });
}

#[gpui::test]
fn guidance_navigates_updates_and_clears_without_changing_settings(cx: &mut TestAppContext) {
    let main = cx.add_window(crate::sidebar::layout_tests::fixture_window);
    let source = cx.update(|cx| {
        let source = main.update(cx, |_, _, cx| cx.weak_entity()).unwrap();
        open_fixture(source.clone(), cx);
        source
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let settings = cx.global::<SettingsWindowHandle>().window.unwrap();
        let guide = main
            .read_with(cx, |view, _| view.agent_guidance.clone())
            .unwrap();
        let response = apply(source.clone(), UiOp::Settings { page: None }, cx);
        let Response::App {
            reply: Reply::SettingsTargets { pages, rows },
        } = response
        else {
            panic!("{response:?}");
        };
        for page in ["sidebar", "fleet", "tabs", "text-shortcuts"] {
            assert!(pages.contains(&page.into()));
        }
        assert!(pages.iter().all(|page| !page.starts_with("settings-")));
        assert!(
            rows.iter()
                .any(|row| row.id == "sidebar-indent" && row.page == "sidebar")
        );
        assert_eq!(
            pages.iter().collect::<std::collections::HashSet<_>>().len(),
            pages.len()
        );
        let op = UiOp::Guide {
            text: Some("This controls indentation".into()),
            highlight: Some("sidebar-indent".into()),
        };
        assert!(matches!(
            apply(source.clone(), op, cx),
            Response::Done { .. }
        ));
        settings
            .read_with(cx, |view, cx| {
                assert_eq!(view.section, Section::Sidebar);
                assert!(view.search_results.is_none());
                assert!(view.guidance_highlight(Some(&guide), cx).is_some());
            })
            .unwrap();
        assert_eq!(guide.read(cx).target, Some("sidebar-indent"));
        apply(
            source.clone(),
            UiOp::Guide {
                text: Some("Updated explanation".into()),
                highlight: None,
            },
            cx,
        );
        assert_eq!(guide.read(cx).text, "Updated explanation");
        assert_eq!(guide.read(cx).target, Some("sidebar-indent"));
        for op in [
            UiOp::Guide {
                text: Some(" ".into()),
                highlight: None,
            },
            UiOp::Guide {
                text: Some("x".repeat(501)),
                highlight: None,
            },
            UiOp::Guide {
                text: None,
                highlight: Some("unknown".into()),
            },
            UiOp::Settings {
                page: Some("unknown".into()),
            },
        ] {
            assert!(matches!(
                apply(source.clone(), op, cx),
                Response::Error { .. }
            ));
            assert_eq!(guide.read(cx).text, "Updated explanation");
        }
        let target = catalog::CATALOG
            .iter()
            .find(|row| row.id == "theme-side")
            .unwrap();
        if !settings
            .read_with(cx, |view, _| view.available(target.availability))
            .unwrap()
        {
            assert!(matches!(
                apply(
                    source.clone(),
                    UiOp::Guide {
                        text: None,
                        highlight: Some(target.id.into())
                    },
                    cx
                ),
                Response::Error {
                    code: ErrorCode::Unsupported,
                    ..
                }
            ));
        }
        apply(
            source.clone(),
            UiOp::Settings {
                page: Some("fonts".into()),
            },
            cx,
        );
        settings
            .read_with(cx, |view, cx| {
                assert_eq!(view.section, Section::Fonts);
                assert!(view.guidance_highlight(Some(&guide), cx).is_none());
            })
            .unwrap();
        apply(
            source,
            UiOp::Guide {
                text: None,
                highlight: None,
            },
            cx,
        );
        assert!(guide.read(cx).target.is_none());
    });
}
