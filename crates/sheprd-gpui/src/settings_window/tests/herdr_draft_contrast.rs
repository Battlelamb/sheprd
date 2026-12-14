use super::*;
use crate::contrast::Contrast;

#[gpui::test]
fn contrast_change_refreshes_explicit_app_theme_while_herdr_draft_is_pending(
    cx: &mut TestAppContext,
) {
    let source = cx.add_window(crate::sidebar::layout_tests::fixture_window);
    let Some(nord) = Theme::builtin("Nord") else {
        panic!("missing built-in Nord theme");
    };
    let nord_high = nord.clone().with_contrast(Contrast::High);
    let Ok(shared) = herdr_settings::Settings::parse_text("[theme]\nname='nord'\n") else {
        panic!("parse shared settings");
    };

    cx.update(|cx| {
        let Ok(weak) = source.update(cx, |view, _, cx| {
            view.config.theme = "Nord".into();
            view.config.contrast = Contrast::Standard;
            view.theme = nord.clone();
            cx.weak_entity()
        }) else {
            panic!("source window");
        };
        open_fixture(weak, cx);
    });
    cx.run_until_parked();
    let settings = cx.update(|cx| {
        let Some(settings) = cx.global::<SettingsWindowHandle>().window else {
            panic!("settings window");
        };
        let _ = settings.update(cx, |view, _, cx| {
            view.shared = Some(shared);
            view.config.theme = "Nord".into();
            view.config.contrast = Contrast::Standard;
            view.theme = nord.clone();
            view.accept_theme_choice(
                themes::Choice {
                    scope: themes::Scope::Herdr,
                    name: "dracula".into(),
                },
                cx,
            );
            assert!(view.theme_dirty());
            assert!(theme_pending(cx));

            // Contrast rises while the Herdr draft is still pending.
            view.config.contrast = Contrast::High;
            view.apply_window_appearance(cx);
        });
        settings
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let Ok(view) = settings.read(cx) else {
            panic!("settings window");
        };
        assert!(view.theme_dirty());
        assert_eq!(view.config.theme, "Nord");
        assert_eq!(view.theme, nord_high);
        let Ok(main) = source.read(cx) else {
            panic!("source window");
        };
        assert_eq!(main.theme, nord_high);
    });

    // Contrast lowers back to Standard while the Herdr draft remains pending.
    cx.update(|cx| {
        let _ = settings.update(cx, |view, _, cx| {
            view.config.contrast = Contrast::Standard;
            view.apply_window_appearance(cx);
        });
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let Ok(view) = settings.read(cx) else {
            panic!("settings window");
        };
        let expected = nord.clone().with_contrast(Contrast::Standard.or_system());
        assert!(view.theme_dirty());
        assert_eq!(view.theme, expected);
        let Ok(main) = source.read(cx) else {
            panic!("source window");
        };
        assert_eq!(main.theme, expected);
    });
}

#[gpui::test]
fn contrast_change_refreshes_uncached_file_theme_while_herdr_draft_is_pending(
    cx: &mut TestAppContext,
) {
    let Ok(directory) = tempfile::tempdir() else {
        panic!("tempdir");
    };
    let path = directory.path().join("custom.conf");
    if let Err(error) = std::fs::write(&path, "background = #1a1b26\nforeground = #c0caf5\n") {
        panic!("write theme: {error}");
    }
    let path_str = path.to_string_lossy().into_owned();
    let Ok(raw) = (Config {
        theme: path_str.clone(),
        ..Default::default()
    })
    .theme_raw(false) else {
        panic!("load raw file theme");
    };
    let high = raw.clone().with_contrast(Contrast::High);
    let Ok(shared) = herdr_settings::Settings::parse_text("[theme]\nname='nord'\n") else {
        panic!("parse shared settings");
    };

    let source = cx.add_window(crate::sidebar::layout_tests::fixture_window);
    cx.update(|cx| {
        let Ok(weak) = source.update(cx, |view, _, cx| {
            view.config.theme = path_str.clone();
            view.config.contrast = Contrast::Standard;
            view.theme = raw.clone();
            cx.weak_entity()
        }) else {
            panic!("source window");
        };
        open_fixture(weak, cx);
    });
    cx.run_until_parked();
    let settings = cx.update(|cx| {
        let Some(settings) = cx.global::<SettingsWindowHandle>().window else {
            panic!("settings window");
        };
        let _ = settings.update(cx, |view, _, cx| {
            view.shared = Some(shared);
            view.config.theme = path_str.clone();
            view.config.contrast = Contrast::Standard;
            view.theme = raw.clone();
            view.accept_theme_choice(
                themes::Choice {
                    scope: themes::Scope::Herdr,
                    name: "dracula".into(),
                },
                cx,
            );
            assert!(view.theme_dirty());
            view.config.contrast = Contrast::High;
            view.apply_window_appearance(cx);
        });
        settings
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let Ok(view) = settings.read(cx) else {
            panic!("settings window");
        };
        assert!(view.theme_dirty());
        assert_eq!(view.theme, high);
        let Ok(main) = source.read(cx) else {
            panic!("source window");
        };
        assert_eq!(main.theme, high);
    });
}

#[gpui::test]
fn in_flight_hover_preview_applies_contrast_current_when_it_lands(cx: &mut TestAppContext) {
    let source = cx.add_window(crate::sidebar::layout_tests::fixture_window);
    let Some(nord) = Theme::builtin("Nord") else {
        panic!("missing built-in Nord theme");
    };
    let nord_high = nord.clone().with_contrast(Contrast::High);
    let weak = cx.update(|cx| {
        let Ok(weak) = source.update(cx, |_, _, cx| cx.weak_entity()) else {
            panic!("source window");
        };
        weak
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = SettingsWindow::new(weak, cx);
        view.theme_io = Some(recording_themes(Default::default(), false));
        view.initialize_theme_browser(window, cx);
        view
    });
    cx.run_until_parked();
    let Some(index) = view.read_with(cx, |view, _| {
        view.themes
            .filtered
            .iter()
            .position(|choice| choice.name == "Nord")
    }) else {
        panic!("Nord missing from filtered themes");
    };

    // Start hovering Nord under Standard contrast, then raise contrast before
    // the background resolve_choice callback runs.
    view.update(cx, |view, cx| {
        view.config.contrast = Contrast::Standard;
        view.hover_theme(Some(index), cx);
        view.config.contrast = Contrast::High;
        view.apply_window_appearance(cx);
    });
    cx.run_until_parked();
    let Ok(main_theme) = source.update(cx, |view, _, _| view.theme.clone()) else {
        panic!("source window");
    };
    assert_eq!(main_theme, nord_high);

    // Lowering contrast while still hovered refreshes the hovered preview too.
    view.update(cx, |view, cx| {
        view.config.contrast = Contrast::Standard;
        view.apply_window_appearance(cx);
    });
    cx.run_until_parked();
    let Ok(main_theme) = source.update(cx, |view, _, _| view.theme.clone()) else {
        panic!("source window");
    };
    assert_eq!(
        main_theme,
        nord.clone().with_contrast(Contrast::Standard.or_system())
    );
}
