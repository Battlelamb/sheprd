use super::*;
use crate::{embed::NewWorktreeEdit, teleport::AgentKind, worktree_landing::Landing};

/// In Moonframe's window the layout draws the branch form from the state
/// the window publishes, and its edits drive the window's own dialog, so
/// creating runs as from the window's form. The listing tabs stay the
/// window's.
#[gpui::test]
fn a_layout_drawn_form_edits_the_windows_dialog(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(760.)));
    open_dialog(&view, cx, false, Tab::New);
    let state = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).hosted_new_worktree());
    // Classic draws its own form and publishes none.
    assert!(state(cx).is_null());
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.hosted = true;
            view.luau_new_worktree = true;
            let host = crate::teleport::host_for(&sheprd_client::ConnectTarget::Local).unwrap();
            let mut picker = crate::worktree_landing::Picker::new(host, Landing::Terminal, false);
            picker.offer(Ok(vec![AgentKind::Claude]));
            view.menu.landing = Some(picker);
            view.menu.worktree.as_mut().unwrap().backend =
                Some(crate::menu::worktree_backend::Backend::HERDR);
            view.hosted_new_worktree_edit(NewWorktreeEdit::Name("Login work".into()), window, cx);
        });
    });
    let published = state(cx);
    let backends = published["backends"].as_array().unwrap();
    assert_eq!(backends[0]["label"], "Herdr");
    assert_eq!(backends[0]["key"], "herdr-core");
    assert_eq!(backends[0]["on"], true);
    assert!(!backends.iter().any(|row| row["key"] == "herdr"));
    assert!(published["backend_hint"].is_null());
    assert_eq!(published["branch"]["value"], "worktree/login-work");
    assert_eq!(published["tabs"].as_array().unwrap().len(), 5);
    assert_eq!(
        published["prompt"]["unasked"],
        crate::i18n::fl!("worktree-prompt-shell")
    );

    let edit = |cx: &mut VisualTestContext, edit: NewWorktreeEdit| {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.hosted_new_worktree_edit(edit, window, cx)
            });
        });
    };
    edit(cx, NewWorktreeEdit::Prompt("Fix the login".into()));
    edit(cx, NewWorktreeEdit::Landing("claude".into()));
    edit(cx, NewWorktreeEdit::Branch("feat/login page".into()));
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.menu.landing.as_ref().unwrap().chosen,
            Landing::Agent(AgentKind::Claude)
        );
        assert_eq!(view.worktree_prompt(cx), Some("Fix the login".into()));
        // Formatted as the window's own field formats what is typed.
        assert_eq!(view.menu.input.as_ref().unwrap().text, "feat/login-page");
    });
    assert!(state(cx)["prompt"]["unasked"].is_null());

    // A listing tab is the window's own: the layout draws nothing then.
    edit(cx, NewWorktreeEdit::Tab("existing".into()));
    assert_eq!(tab(&view, cx), Tab::Existing);
    assert!(state(cx).is_null());
    assert!(!cx.update(|_, cx| view.read(cx).luau_new_worktree_open()));
    // Edits sent once the form is gone are ignored.
    edit(cx, NewWorktreeEdit::Cancel);
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).menu.page,
            Some(Page::Dialog(WorkspaceAction::NewWorktree))
        );
    });
}
