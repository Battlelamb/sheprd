//! A new install's bar holds Workspaces alone; each other icon joins once
//! its section has something to show, and stays once opened.
use super::{
    sections::{self, local},
    *,
};
use gpui::{Entity, VisualTestContext};
use std::sync::Arc;

fn in_bar(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> Vec<ActivityPanel> {
    cx.update(|_, cx| {
        let view = view.read(cx);
        let reveal = view.activity_reveal(cx);
        ActivityPanel::ALL
            .iter()
            .copied()
            .filter(|panel| view.activity_panel_in_bar(*panel, &reveal, cx))
            .collect()
    })
}

/// A host connected with no workspaces' agents: a first launch.
fn fresh(cx: &mut gpui::TestAppContext) -> (Entity<SheprdWindow>, &mut VisualTestContext) {
    let (view, cx) = local(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            let mut listing = crate::sidebar::layout_tests::snapshot(1);
            listing.agents.clear();
            view.live.snapshot = Some(Arc::new(listing));
        })
    });
    (view, cx)
}

#[gpui::test]
fn a_first_launch_bar_holds_workspaces_alone(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fresh(cx);
    assert_eq!(in_bar(&view, cx), [ActivityPanel::Workspaces]);
    // Every section still exists for the palette, links, and the CLI.
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.activity_panel_listed(ActivityPanel::Usage));
        assert!(view.activity_panel_listed(ActivityPanel::PullRequests));
    });
}

#[gpui::test]
fn agents_and_forges_bring_their_sections(cx: &mut gpui::TestAppContext) {
    let (view, cx) = local(cx);
    let panels = in_bar(&view, cx);
    assert!(panels.contains(&ActivityPanel::Overview), "{panels:?}");
    // An agent alone has written no memory and set up no bot.
    for panel in [
        ActivityPanel::Memory,
        ActivityPanel::Bots,
        ActivityPanel::PullRequests,
    ] {
        assert!(!panels.contains(&panel), "{panel:?}: {panels:?}");
    }

    cx.update(|_, cx| view.update(cx, |view, _| view.activity.forge_listed = true));
    let panels = in_bar(&view, cx);
    assert!(panels.contains(&ActivityPanel::PullRequests));
    assert!(panels.contains(&ActivityPanel::Issues));
}

#[gpui::test]
fn an_opened_section_keeps_its_icon(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fresh(cx);
    sections::show(&view, cx, ActivityPanel::Usage);
    assert!(in_bar(&view, cx).contains(&ActivityPanel::Usage), "shown");
    sections::show(&view, cx, ActivityPanel::Workspaces);
    assert_eq!(
        in_bar(&view, cx),
        [ActivityPanel::Workspaces, ActivityPanel::Usage],
        "opened before, though still empty"
    );
}

#[gpui::test]
fn the_agents_panel_waits_for_the_first_agent(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fresh(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            assert!(!view.agents_panel_shown(), "nothing to list");
            // A host still connecting may hold agents; one that is down,
            // such as a Herdr 1 never installed, holds none.
            view.live.snapshot = None;
            view.live.status = crate::state::ConnectionStatus::AwaitingSnapshot;
            assert!(view.agents_panel_shown(), "connecting");
            view.live.status = crate::state::ConnectionStatus::Disconnected;
            assert!(!view.agents_panel_shown(), "down");
        })
    });
}

#[gpui::test]
fn listed_agents_keep_their_panel(cx: &mut gpui::TestAppContext) {
    let (view, cx) = local(cx);
    cx.update(|_, cx| assert!(view.read(cx).agents_panel_shown()));
}
