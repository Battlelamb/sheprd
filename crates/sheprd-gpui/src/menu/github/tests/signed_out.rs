//! When the window is certain that no account reads GitHub.
use super::*;
use crate::{
    github::{Account, Auth},
    menu::github::AdditionalAccount,
};

const ID: &str = "0123456789abcdef0123456789abcdef";

fn additional(auth: Auth) -> AdditionalAccount {
    AdditionalAccount {
        id: ID.into(),
        server: crate::github::Server::GitHub,
        owners: Vec::new(),
        auth,
    }
}

#[gpui::test]
fn the_main_account_alone_is_signed_out_once_it_was_looked_for(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            assert!(!view.github_signed_out());
            view.menu.github = Auth::no_account_fixture();
            assert!(view.github_signed_out());
            view.menu.github = Auth::connected_fixture();
            assert!(!view.github_signed_out());
        });
    });
}

#[gpui::test]
fn another_sign_in_that_reads_github_or_may_yet_is_not_signed_out(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.menu.github = Auth::no_account_fixture();

            view.menu.github_accounts = vec![additional(Auth::connected_fixture())];
            assert!(!view.github_signed_out());
            // Its saved sign-in is not read yet.
            let unread = Auth::for_account(Account::additional(ID).unwrap());
            view.menu.github_accounts = vec![additional(unread)];
            assert!(!view.github_signed_out());
            view.menu.github_accounts = vec![additional(Auth::no_account_fixture())];
            assert!(view.github_signed_out());

            // A device's own account.
            view.menu
                .github_hosts
                .insert("ssh:test".into(), Auth::connected_fixture());
            assert!(!view.github_signed_out());
        });
    });
}
