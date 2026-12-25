//! Names given to a Herdr 2 tab and its panes are saved with the tab, so
//! every window showing it takes a rename made in another.

use super::commands::{id, window_with_split};
use crate::{
    browser::{Location, Store},
    core_terminals::menu::{Target, clean_name},
};
use gpui::TestAppContext;

#[gpui::test]
fn a_rename_saved_by_another_window_is_taken_and_kept(cx: &mut TestAppContext) {
    let (view, cx, tab) = window_with_split(cx, &["t1", "t2"]);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_core_name(&Target::Tab(tab), clean_name("build"), cx);
            view.save_core_panes(cx);
        })
    });
    // Another window renames the tab and a pane, and saves it.
    cx.update(|_, cx| {
        let mut location = cx.global::<Store>().get(tab).unwrap().location.clone();
        let Some(Location::CoreTerminal { name, names, .. }) = &mut location else {
            panic!("a Herdr 2 tab");
        };
        *name = Some("deploy".into());
        names.insert(id("t2"), "logs".into());
        Store::update(cx, |store| store.visited(tab, location, None));
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.sync_core_views(cx);
            let shown = &view.core_terminals.tabs[&tab];
            assert_eq!(shown.name.as_deref(), Some("deploy"));
            assert_eq!(view.core_pane_label(tab, &id("t2"), cx).0, "logs");
            // This window's next save keeps them rather than undoing them.
            view.core_terminals.tabs.get_mut(&tab).unwrap().unsaved = true;
            view.save_core_panes(cx);
        })
    });
    let saved = cx.update(|_, cx| cx.global::<Store>().get(tab).unwrap().location.clone());
    let Some(Location::CoreTerminal { name, names, .. }) = saved else {
        panic!("a Herdr 2 tab");
    };
    assert_eq!(name.as_deref(), Some("deploy"));
    assert_eq!(names.get(&id("t2")).map(String::as_str), Some("logs"));
}

#[gpui::test]
fn a_window_that_no_longer_shows_a_tab_keeps_its_old_title_to_itself(cx: &mut TestAppContext) {
    let (view, cx, tab) = window_with_split(cx, &["t1"]);
    let pane = Target::Pane {
        tab,
        terminal: id("t1"),
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_core_name(&pane, clean_name("shell"), cx);
            view.save_core_panes(cx);
        })
    });
    // The tab goes to a workspace this window does not show, so its copy
    // here is not read again, and another window renames it.
    cx.update(|_, cx| {
        let mut location = cx.global::<Store>().get(tab).unwrap().location.clone();
        let Some(Location::CoreTerminal { name, .. }) = &mut location else {
            panic!("a Herdr 2 tab");
        };
        *name = Some("deploy".into());
        Store::update(cx, |store| {
            assert!(store.move_to_workspace(tab, "elsewhere"));
            store.visited(tab, location, Some("deploy"))
        });
    });
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.sync_core_views(cx);
            view.poll_core_panes(window, cx);
        })
    });
    let title = cx.update(|_, cx| cx.global::<Store>().get(tab).unwrap().title.clone());
    assert_eq!(title, "deploy");
}

#[gpui::test]
fn background_agent_names_follow_other_windows_and_keep_local_edits(cx: &mut TestAppContext) {
    let (view, cx, tab) = window_with_split(cx, &["t1", "t2", "t3"]);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let pane = |name| Target::Pane {
                tab,
                terminal: id(name),
            };
            view.set_core_name(&pane("t1"), Some("Original".into()), cx);
            view.set_core_name(&pane("t2"), Some("Runner".into()), cx);
            view.save_core_panes(cx);
            view.set_core_name(&pane("t2"), None, cx);
            view.set_core_name(&pane("t3"), Some("Local".into()), cx);

            Store::update(cx, |store| {
                assert!(store.move_to_workspace(tab, "elsewhere"))
            });
            let before = view.hosted_stamp(cx);
            let mut location = cx.global::<Store>().get(tab).unwrap().location.clone();
            let Some(Location::CoreTerminal { names, .. }) = &mut location else {
                panic!("a Herdr 2 tab");
            };
            names.insert(id("t1"), "Remote".into());
            names.insert(id("t2"), "Other runner".into());
            names.insert(id("t3"), "Other split".into());
            Store::update(cx, |store| store.visited(tab, location, None));
            assert!(view.hosted_stamp(cx) != before);
            view.sync_core_views(cx);
            assert_eq!(
                view.core_terminals.pane_name(tab, &id("t1"), cx),
                Some("Remote")
            );
            assert_eq!(view.core_terminals.pane_name(tab, &id("t2"), cx), None);
            assert_eq!(
                view.core_terminals.pane_name(tab, &id("t3"), cx),
                Some("Local")
            );

            view.save_core_panes(cx);
            view.forget_core_tabs_for_test();
            assert_eq!(
                view.core_terminals.pane_name(tab, &id("t1"), cx),
                Some("Remote")
            );
            assert_eq!(view.core_terminals.pane_name(tab, &id("t2"), cx), None);
            assert_eq!(
                view.core_terminals.pane_name(tab, &id("t3"), cx),
                Some("Local")
            );
        })
    });
}
