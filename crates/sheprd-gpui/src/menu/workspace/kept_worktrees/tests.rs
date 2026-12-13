#![allow(clippy::unwrap_used)]

use crate::{
    embed::NewWorktreeEdit as Edit,
    menu::{
        workspace::Ask,
        worktree_source::Tab,
        worktree_tests::{local_listings::install_local_listings, open_dialog},
    },
    sidebar::layout_tests::fixture_window,
    teleport::{AgentKind, host_for},
    worktree_landing::{Landing, Picker},
};
use sheprd_chat_protocol::Agent;

#[gpui::test]
fn only_a_reviewed_open_carries_the_chosen_chat_and_prompt(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    open_dialog(&view, cx, true, Tab::New);
    install_local_listings(&view, cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.hosted = true;
            view.luau_new_worktree = true;
            let host = host_for(&sheprd_client::ConnectTarget::Local).unwrap();
            let mut picker = Picker::new(host, Landing::Terminal, true);
            picker.offer(Ok(vec![AgentKind::Codex]));
            view.menu.landing = Some(picker);
            view.select_worktree_tab(Tab::Existing, window, cx);
            view.pick_worktree_row(0, cx);
            for edit in [
                Edit::Name("Release".into()),
                Edit::Landing("chat-codex".into()),
                Edit::Prompt("Check the build".into()),
            ] {
                view.hosted_new_worktree_edit(edit, window, cx);
            }
            let prompt = view.worktree_prompt(cx);
            view.menu.landing.as_mut().unwrap().prompt = prompt;
            let ask = Ask::Open {
                path: "/worktrees/agent-launcher/fix-login".into(),
            };
            let request =
                view.dialog_checkout_request("/fixture/agent-launcher".into(), ask.clone(), cx);
            assert_eq!(request.landing.chosen, Some(Landing::Chat(Agent::Codex)));
            assert_eq!(request.landing.label.as_deref(), Some("Release"));
            assert_eq!(request.landing.prompt.as_deref(), Some("Check the build"));
            assert!(request.landing.setup.is_none());
            view.select_worktree_tab(Tab::Existing, window, cx);
            let plain = view.dialog_checkout_request("/fixture/agent-launcher".into(), ask, cx);
            assert!(plain.landing.chosen.is_none() && plain.landing.prompt.is_none());
        });
    });
}
