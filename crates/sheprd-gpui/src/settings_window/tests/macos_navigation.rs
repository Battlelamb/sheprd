//! Regression tests for the macOS-style Settings shell: drill-down
//! navigation, Back/Forward history, breadcrumb parent click, inline search
//! toggles, scope filter pills, and the live mini-preview.
use super::*;
use crate::config::preferences::Preference;
use crate::settings_window::{controls::preferences::PreferenceIo, search::Filter};
use gpui::{px, size};
use std::sync::{Arc, Mutex};

#[gpui::test]
fn drill_down_breadcrumb_and_history_navigate_between_parent_and_subpage(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(2200.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select_section(Section::Sidebar, window, cx);
        });
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("settings-mini-preview").is_some());
    assert!(cx.debug_bounds("settings-breadcrumb-parent").is_none());

    let drill_card = cx.debug_bounds("workspace-drill-card").unwrap();
    let first_drill = cx.debug_bounds("workspace-drill-tabs").unwrap();
    let last_drill = cx.debug_bounds("workspace-drill-indicators").unwrap();
    for (label, row) in [("first", first_drill), ("last", last_drill)] {
        assert!(
            (row.left() - (drill_card.left() + px(1.))).abs() < px(0.5),
            "{label} drill row should span card left edge: row={row:?} card={drill_card:?}"
        );
        assert!(
            (row.right() - (drill_card.right() - px(1.))).abs() < px(0.5),
            "{label} drill row should span card right edge: row={row:?} card={drill_card:?}"
        );
    }
    assert!(
        (first_drill.top() - (drill_card.top() + px(1.))).abs() < px(0.5),
        "first drill row should touch card top border: row={first_drill:?} card={drill_card:?}"
    );
    assert!(
        (last_drill.bottom() - (drill_card.bottom() - px(1.))).abs() < px(0.5),
        "last drill row should touch card bottom border: row={last_drill:?} card={drill_card:?}"
    );

    let tabs_drill = first_drill.center();
    cx.simulate_click(tabs_drill, Default::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.section, Section::Tabs));

    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("settings-breadcrumb-parent").is_some());

    let back = cx.debug_bounds("settings-nav-back").unwrap().center();
    cx.simulate_click(back, Default::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.section, Section::Sidebar));

    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    let forward = cx.debug_bounds("settings-nav-forward").unwrap().center();
    cx.simulate_click(forward, Default::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.section, Section::Tabs));

    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    let parent = cx
        .debug_bounds("settings-breadcrumb-parent")
        .unwrap()
        .center();
    cx.simulate_click(parent, Default::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.section, Section::Sidebar));
}

#[gpui::test]
fn scope_filter_pills_and_inline_search_toggle_work_without_leaving_results(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    let edits = Arc::new(Mutex::new(Vec::new()));
    let captured = edits.clone();
    view.update(cx, |view, cx| {
        view.controls.preference_io = Some(PreferenceIo {
            write: Arc::new(move |edit| {
                captured.lock().unwrap().push(edit);
                Ok(())
            }),
            load: Arc::new(skill_load),
        });
        view.config.smooth_scroll = !Config::default().smooth_scroll;
        cx.notify();
    });
    cx.simulate_resize(size(px(960.), px(2200.)));
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    let modified_tab = cx
        .debug_bounds("settings-filter-modified")
        .unwrap()
        .center();
    assert!(
        cx.debug_bounds("settings-filter-modified-count").is_some(),
        "modified tab shows the count badge when settings differ from default"
    );
    assert!(cx.debug_bounds("settings-filter-herdr").is_none());
    assert!(cx.debug_bounds("settings-filter-sheprd").is_none());
    cx.simulate_click(modified_tab, Default::default());
    cx.run_until_parked();
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.search_filter, Filter::Modified);
        assert!(
            view.visible_results()
                .iter()
                .any(|i| catalog::CATALOG[*i].id == "general-smooth-scroll")
        );
    });

    let toggle = cx
        .debug_bounds("search-inline-general-smooth-scroll")
        .unwrap()
        .center();
    cx.simulate_click(toggle, Default::default());
    cx.run_until_parked();
    assert_eq!(
        edits.lock().unwrap().pop(),
        Some(Preference::SmoothScroll(Config::default().smooth_scroll))
    );
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.search_filter,
            Filter::Modified,
            "inline toggle keeps search results open"
        );
    });

    let all_tab = cx.debug_bounds("settings-filter-all").unwrap().center();
    cx.simulate_click(all_tab, Default::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.search_filter, Filter::All);
        assert!(!view.showing_search());
    });
}

fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn seed_multi_digit_modified(config: &mut Config) {
    config.smooth_scroll = !config.smooth_scroll;
    config.show_listening_ports = !config.show_listening_ports;
    config.agent_checkpoints = !config.agent_checkpoints;
    config.remove_merged_worktrees = !config.remove_merged_worktrees;
    config.show_agents = !config.show_agents;
    config.show_agents_header = !config.show_agents_header;
    config.show_sidebar_search = !config.show_sidebar_search;
    config.show_repository_icons = !config.show_repository_icons;
    config.show_device_icons = !config.show_device_icons;
    config.show_sidebar_gpu_load = !config.show_sidebar_gpu_load;
    config.show_sidebar_disk_space = !config.show_sidebar_disk_space;
    config.show_network_quality = !config.show_network_quality;
}

fn assert_scope_filter_strip(
    cx: &mut VisualTestContext,
    context: &str,
    expect_badge: bool,
    single_row: bool,
) {
    let strip = cx.debug_bounds("settings-search-filters").unwrap();
    let edge = cx.debug_bounds("settings-navigation-resize").unwrap();
    let all = cx.debug_bounds("settings-filter-all").unwrap();
    let modified = cx.debug_bounds("settings-filter-modified").unwrap();

    assert!(
        cx.debug_bounds("settings-filter-herdr").is_none(),
        "{context}: Herdr filter tab should not render"
    );
    assert!(
        cx.debug_bounds("settings-filter-sheprd").is_none(),
        "{context}: Sheprd filter tab should not render"
    );
    assert!(
        strip.right() <= edge.right() + px(1.),
        "{context}: filter strip spills past sidebar: strip={strip:?} edge={edge:?}"
    );
    for (name, tab) in [("all", all), ("modified", modified)] {
        assert!(
            tab.size.width > px(0.) && tab.size.height > px(0.),
            "{context}: {name} collapsed: {tab:?}"
        );
        assert!(
            tab.left() >= strip.left() - px(1.)
                && tab.right() <= strip.right() + px(1.)
                && tab.top() >= strip.top() - px(1.)
                && tab.bottom() <= strip.bottom() + px(1.),
            "{context}: {name} spills outside strip: tab={tab:?} strip={strip:?}"
        );
    }
    if single_row {
        assert!(
            (all.top() - modified.top()).abs() < px(1.),
            "{context}: tabs misaligned vertically: all={all:?} modified={modified:?}"
        );
        assert!(
            all.right() <= modified.left() + px(1.),
            "{context}: tabs overlap horizontally: all={all:?} modified={modified:?}"
        );
    } else {
        let separated =
            all.right() <= modified.left() + px(1.) || modified.top() >= all.bottom() - px(1.);
        assert!(
            separated,
            "{context}: tabs overlap: all={all:?} modified={modified:?}"
        );
    }
    if expect_badge {
        let label = cx.debug_bounds("settings-filter-modified-label").unwrap();
        let badge = cx.debug_bounds("settings-filter-modified-count").unwrap();
        for (name, part) in [("modified-label", label), ("modified-badge", badge)] {
            assert!(
                part.size.width > px(0.) && part.size.height > px(0.),
                "{context}: {name} collapsed: {part:?}"
            );
            assert!(
                part.left() >= modified.left() - px(1.)
                    && part.right() <= modified.right() + px(1.)
                    && part.top() >= modified.top() - px(1.)
                    && part.bottom() <= modified.bottom() + px(1.),
                "{context}: {name} spills outside tab: part={part:?} tab={modified:?}"
            );
        }
        assert!(
            label.right() <= badge.left() + px(1.),
            "{context}: modified label and badge overlap: label={label:?} badge={badge:?}"
        );
    }
}

fn assert_stacked_chat_rows(cx: &mut VisualTestContext, context: &str) {
    use crate::config::{ChatLauncher, ChatLayoutMode};

    for (row_id, desc_id, prefix, count) in [
        (
            "chat-layout",
            "chat-layout-description",
            "chat-layout-control",
            ChatLayoutMode::ALL.len(),
        ),
        (
            "chat-launcher",
            "chat-launcher-description",
            "chat-launcher-control",
            ChatLauncher::ALL.len(),
        ),
    ] {
        let row = cx.debug_bounds(row_id).unwrap();
        let desc = cx.debug_bounds(desc_id).unwrap();
        assert!(
            desc.size.width >= row.size.width - px(4.),
            "{context}: {desc_id} should span full row width: desc={desc:?} row={row:?}"
        );
        let segments: Vec<_> = (0..count)
            .map(|index| {
                let selector = leak(format!("{prefix}-{index}"));
                cx.debug_bounds(selector)
                    .unwrap_or_else(|| panic!("{context}: missing {selector}"))
            })
            .collect();
        for (index, seg) in segments.iter().enumerate() {
            assert!(
                seg.size.width > px(0.) && seg.size.height > px(0.),
                "{context}: {prefix}-{index} collapsed: {seg:?}"
            );
            assert!(
                seg.top() >= desc.bottom() - px(1.),
                "{context}: {prefix}-{index} overlaps description: seg={seg:?} desc={desc:?}"
            );
            assert!(
                seg.left() >= row.left() - px(1.)
                    && seg.right() <= row.right() + px(1.)
                    && seg.bottom() <= row.bottom() + px(1.),
                "{context}: {prefix}-{index} spills outside row: seg={seg:?} row={row:?}"
            );
        }
        for (i, a) in segments.iter().enumerate() {
            for (j, b) in segments.iter().enumerate().skip(i + 1) {
                let separated = a.right() <= b.left() + px(1.)
                    || b.right() <= a.left() + px(1.)
                    || a.bottom() <= b.top() + px(1.)
                    || b.bottom() <= a.top() + px(1.);
                assert!(
                    separated,
                    "{context}: {prefix}-{i} and {prefix}-{j} overlap: a={a:?} b={b:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn scope_filters_lay_out_as_a_single_tab_strip(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, cx| {
        seed_multi_digit_modified(&mut view.config);
        assert!(view.modified_count() >= 10);
        cx.notify();
    });
    for (width, nav_width, label) in [
        (960., None, "960px default sidebar"),
        (680., None, "680px default sidebar"),
        (680., Some(150.), "680px min sidebar"),
    ] {
        view.update(cx, |view, cx| {
            view.navigation_width.restore(nav_width);
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(780.)));
        cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
        assert_scope_filter_strip(cx, label, true, true);
    }
}

#[test]
fn scope_filters_stay_aligned_under_en_xa_at_minimum_width() {
    crate::i18n::leak_tests::under_en_xa("Settings en-XA scope filters", |cx, _| {
        let (view, cx) = cx.add_window_view(skill_fixture);
        view.update(cx, |view, cx| {
            seed_multi_digit_modified(&mut view.config);
            assert!(view.modified_count() >= 10);
            cx.notify();
        });
        for (width, nav_width, label) in [
            (960., None, "en-XA 960px default sidebar"),
            (680., Some(150.), "en-XA 680px min sidebar"),
        ] {
            view.update(cx, |view, cx| {
                view.navigation_width.restore(nav_width);
                cx.notify();
            });
            cx.simulate_resize(size(px(width), px(780.)));
            crate::i18n::leak_tests::draw(cx);
            assert_scope_filter_strip(cx, label, true, false);
        }
    });
}

#[gpui::test]
fn wide_segmented_chat_rows_stack_controls_below_full_width_descriptions(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.config.features.acp_chats = true;
            view.select_section(Section::Chat, window, cx);
        });
    });
    for (width, label) in [(960., "960px"), (680., "680px")] {
        cx.simulate_resize(size(px(width), px(1400.)));
        cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
        assert_stacked_chat_rows(cx, label);
    }
}

#[test]
fn wide_segmented_chat_rows_wrap_inside_card_under_en_xa() {
    crate::i18n::leak_tests::under_en_xa("Settings en-XA chat segmented rows", |cx, _| {
        let (view, cx) = cx.add_window_view(skill_fixture);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.config.features.acp_chats = true;
                view.select_section(Section::Chat, window, cx);
            });
        });
        for (width, label) in [(960., "en-XA 960px"), (680., "en-XA 680px")] {
            cx.simulate_resize(size(px(width), px(1600.)));
            crate::i18n::leak_tests::draw(cx);
            assert_stacked_chat_rows(cx, label);
        }
    });
}

#[gpui::test]
fn modified_reports_individual_padding_sides_and_changed_shared_settings(cx: &mut TestAppContext) {
    use crate::config::Sides;
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, _| {
        let default_x = Config::default().terminal_padding.x;
        view.config.terminal_padding.x =
            Sides::new(default_x.start() + 4., default_x.end()).unwrap();
        assert!(view.is_modified("theme-padding-left"));
        assert!(!view.is_modified("theme-padding-right"));
        assert!(!view.is_modified("theme-padding-top"));
        assert!(!view.is_modified("theme-padding-bottom"));

        let shared = herdr_settings::Settings::parse_text(
            "[ui]\ncopy_on_select = false\ntab_bar_position = \"bottom\"\nhide_tab_bar_when_single_tab = true\n[ui.sound]\nenabled = false\n[ui.toast]\ndelivery = \"system\"\n[experimental]\npane_history = true\n",
        )
        .unwrap();
        view.shared = Some(shared);
        for id in [
            "general-copy-on-select",
            "tabs-position",
            "tabs-hide-single",
            "tabs-pane-history",
            "notif-sound",
        ] {
            assert!(view.is_modified(id), "{id} should be marked modified");
        }
        // Herdr's own delivery is not Sheprd's.
        assert!(!view.is_modified("notif-delivery"));
    });
}

#[gpui::test]
fn blocked_navigation_leaves_back_and_forward_history_unchanged(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select_section(Section::Sidebar, window, cx);
            view.select_section(Section::Tabs, window, cx);
            view.go_back(window, cx);
            assert_eq!(view.section, Section::Sidebar);
            assert_eq!(view.nav_back, vec![Section::General]);
            assert_eq!(view.nav_forward, vec![Section::Tabs]);

            // An open hex edit while busy blocks navigation; history must not mutate.
            view.begin_hex_edit("local", window, cx);
            view.saving = true;

            view.go_back(window, cx);
            assert_eq!(view.section, Section::Sidebar);
            assert_eq!(view.nav_back, vec![Section::General]);
            assert_eq!(view.nav_forward, vec![Section::Tabs]);

            view.go_forward(window, cx);
            assert_eq!(view.section, Section::Sidebar);
            assert_eq!(view.nav_back, vec![Section::General]);
            assert_eq!(view.nav_forward, vec![Section::Tabs]);

            view.select_section(Section::Fonts, window, cx);
            assert_eq!(view.section, Section::Sidebar);
            assert_eq!(view.nav_back, vec![Section::General]);
            assert_eq!(view.nav_forward, vec![Section::Tabs]);
        });
    });
}

#[gpui::test]
fn virtual_macs_and_fleet_open_directly_from_sidebar_as_root_panes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(900.)));
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    let fleet_row = cx
        .debug_bounds(leak(Pane::Fleet.selector()))
        .unwrap_or_else(|| panic!("Fleet pane in sidebar"))
        .center();
    cx.simulate_click(fleet_row, Default::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.section, Section::Fleet));
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(
        cx.debug_bounds("settings-breadcrumb-parent").is_none(),
        "Fleet is a top-level pane, not a drill-down sub-page"
    );

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let machines_row = cx
            .debug_bounds(leak(Pane::Machines.selector()))
            .unwrap_or_else(|| panic!("Virtual machines pane in sidebar"))
            .center();
        cx.simulate_click(machines_row, Default::default());
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.section, Section::Machines));
        cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
        assert!(
            cx.debug_bounds("settings-breadcrumb-parent").is_none(),
            "Virtual machines is a top-level pane, not a drill-down sub-page"
        );
    }
}

#[gpui::test]
fn voice_opens_directly_from_sidebar_and_is_removed_from_chat_drill_down(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(1200.)));
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    let voice_row = cx
        .debug_bounds(leak(Pane::Voice.selector()))
        .unwrap_or_else(|| panic!("Voice pane in sidebar"))
        .center();
    cx.simulate_click(voice_row, Default::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.section, Section::Voice));
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(
        cx.debug_bounds("settings-breadcrumb-parent").is_none(),
        "Voice is a top-level pane, not a drill-down sub-page"
    );

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select_section(Section::Chat, window, cx);
        });
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(
        cx.debug_bounds("chat-drill-voice").is_none(),
        "Voice drill-down row should no longer appear in Agents & chat"
    );
    assert!(
        cx.debug_bounds("chat-drill-text-shortcuts").is_some(),
        "Text shortcuts drill-down row stays in Agents & chat"
    );
}
