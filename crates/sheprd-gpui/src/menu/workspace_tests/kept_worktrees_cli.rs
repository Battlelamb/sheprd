//! A new worktree asked for with `sheprd worktree create --yes`: no dialog
//! opens, the made checkout lands in a workspace kept in the background,
//! and the caller hears what was made, or Git's refusal.

use super::kept_worktrees::{LINKED, NEW, window};
use crate::menu::{
    KeptAnswer, KeptCreated, KeptDone, KeptNotMade,
    workspace::{Ask, KeptLanding},
};
use gpui::TestAppContext;
use std::path::Path;

fn made(branch: &str) -> crate::Result<(Ask, String)> {
    Ok((
        Ask::Create {
            branch: branch.into(),
            base: "refs/heads/main".into(),
            label: None,
        },
        NEW.into(),
    ))
}

#[gpui::test]
fn a_creation_lands_in_the_background_and_answers_with_its_workspace(cx: &mut TestAppContext) {
    let (view, cx, id) = window(cx, LINKED, Some(true));
    let answer = KeptAnswer::default();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_kept_workspace(&id, cx);
            view.kept_worktree_done.push(KeptDone::Checkout {
                request: "kept-cli-1".into(),
                landing: Box::new(KeptLanding::in_background(
                    view.endpoints[0].connection.target.clone(),
                    answer.clone(),
                    "lane",
                )),
                result: made("lane"),
            });
            view.poll_kept_worktree(window, cx);
        })
    });
    view.read_with(cx, |view, _| {
        let kept = view.kept_workspace_at(Path::new(NEW)).unwrap();
        assert_eq!(
            view.kept_in_front(),
            Some(id.as_str()),
            "the person's workspace stays in front"
        );
        assert!(view.menu.page.is_none());
        assert!(view.local_error.is_none());
        assert_eq!(
            answer.take(),
            Some(Ok(KeptCreated {
                host: view.endpoints[0].id.clone(),
                workspace: kept,
                path: NEW.into(),
                branch: "lane".into(),
            }))
        );
    });
    assert_eq!(answer.take(), None, "told once");
}

#[gpui::test]
fn a_refused_creation_answers_with_the_reason_and_leaves_the_window_alone(cx: &mut TestAppContext) {
    let (view, cx, _) = window(cx, LINKED, Some(true));
    let answer = KeptAnswer::default();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.kept_worktree_done.push(KeptDone::Checkout {
                request: "kept-cli-2".into(),
                landing: Box::new(KeptLanding::in_background(
                    view.endpoints[0].connection.target.clone(),
                    answer.clone(),
                    "lane",
                )),
                result: Err(crate::Error::InvalidBranchName),
            });
            view.poll_kept_worktree(window, cx);
        })
    });
    view.read_with(cx, |view, _| {
        assert!(view.kept_workspace_at(Path::new(NEW)).is_none());
        assert!(view.menu.error.is_none());
        assert!(view.local_error.is_none(), "the caller reports it");
    });
    assert_eq!(
        answer.take(),
        Some(Err(KeptNotMade::Refused(
            crate::Error::InvalidBranchName.to_string()
        )))
    );
}

#[gpui::test]
fn a_creation_starts_without_opening_the_dialog(cx: &mut TestAppContext) {
    let (view, cx, id) = window(cx, LINKED, Some(true));
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let refused = view.create_kept_worktree_now(
                0,
                &id,
                Some("a..b".into()),
                None,
                None,
                KeptAnswer::default(),
                cx,
            );
            assert!(matches!(refused, Err(crate::Error::InvalidBranchName)));
            view.create_kept_worktree_now(
                0,
                &id,
                Some("lane".into()),
                Some("main"),
                None,
                KeptAnswer::default(),
                cx,
            )
            .unwrap();
            assert!(view.menu.page.is_none());
            assert!(
                view.menu.creation.is_none(),
                "no dialog creation is pending"
            );
        })
    });
}

/// The setup script of a creation without the dialog starts in a tab of the
/// new workspace without bringing that workspace to the front.
#[gpui::test]
fn its_setup_tab_starts_without_taking_the_front(cx: &mut TestAppContext) {
    let (view, cx, id) = window(cx, LINKED, Some(true));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_kept_workspace(&id, cx);
            view.kept_worktree_done.push(KeptDone::Checkout {
                request: "kept-cli-3".into(),
                landing: Box::new(KeptLanding::in_background(
                    view.endpoints[0].connection.target.clone(),
                    KeptAnswer::default(),
                    "lane",
                )),
                result: made("lane"),
            });
            view.poll_kept_worktree(window, cx);
            let kept = view.kept_workspace_at(Path::new(NEW)).unwrap();
            view.start_in_kept_workspace(&kept, sheprd_backend::Spawn::default(), false, cx)
                .unwrap();
            assert_eq!(view.kept_in_front(), Some(id.as_str()));
            view.start_in_kept_workspace(&kept, sheprd_backend::Spawn::default(), true, cx)
                .unwrap();
            assert_eq!(
                view.kept_in_front(),
                Some(kept.as_str()),
                "a script asked for comes forward"
            );
        })
    });
}

/// Selecting another host while Git runs is the person's choice: the made
/// checkout lands on the host it was asked on without selecting it again.
#[gpui::test]
fn a_creation_lands_on_its_host_without_selecting_it_again(cx: &mut TestAppContext) {
    let (view, cx, _) = window(cx, LINKED, Some(true));
    let answer = KeptAnswer::default();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.endpoints.push(crate::endpoint::Endpoint::new(
                "ssh:box".into(),
                "Box".into(),
                sheprd_client::ConnectTarget::Ssh {
                    target: "box".into(),
                    session: "work".into(),
                },
                true,
            ));
            let elsewhere = view.endpoints.len() - 1;
            view.selected_endpoint = elsewhere;
            view.kept_worktree_done.push(KeptDone::Checkout {
                request: "kept-cli-4".into(),
                landing: Box::new(KeptLanding::in_background(
                    view.endpoints[0].connection.target.clone(),
                    answer.clone(),
                    "lane",
                )),
                result: made("lane"),
            });
            view.poll_kept_worktree(window, cx);
            assert_eq!(view.selected_endpoint, elsewhere, "the host stays selected");
            let here = crate::browser::scope(&view.endpoints[0]);
            let kept = view.kept_workspace_in(&here, Path::new(NEW), cx).unwrap();
            assert_eq!(
                answer.take().unwrap().unwrap().workspace,
                kept,
                "kept on the host it was asked on"
            );
        })
    });
}

/// What a remote caller of `worktree create --yes` reads once Git is done:
/// nothing while it runs, then one reply, the new workspace or Git's
/// refusal, and never a second.
#[gpui::test]
fn a_remote_creation_replies_once_with_what_git_did(cx: &mut TestAppContext) {
    use crate::control::{
        protocol::work::{Reply, WorktreeInfo},
        server::RemoteCreation,
    };
    let (view, cx, _) = window(cx, LINKED, Some(true));
    let reply =
        |result: crate::Result<(Ask, String)>, branch: &str, cx: &mut gpui::VisualTestContext| {
            let answer = KeptAnswer::default();
            let creating = RemoteCreation::new(answer.clone());
            assert_eq!(creating.reply(), None, "nothing while Git runs");
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.kept_worktree_done.push(KeptDone::Checkout {
                        request: format!("kept-cli-{branch}"),
                        landing: Box::new(KeptLanding::in_background(
                            view.endpoints[0].connection.target.clone(),
                            answer,
                            branch,
                        )),
                        result,
                    });
                    view.poll_kept_worktree(window, cx);
                })
            });
            let text = creating.reply().unwrap();
            assert_eq!(creating.reply(), None, "replied once");
            assert!(text.len() <= crate::control::protocol::work::remote::MAX_REPLY);
            serde_json::from_str::<crate::control::Response>(&text).unwrap()
        };
    let made = reply(made("lane"), "lane", cx);
    let kept = view.read_with(cx, |view, _| {
        view.kept_workspace_at(Path::new(NEW)).unwrap()
    });
    let host = view.read_with(cx, |view, _| view.endpoints[0].id.clone());
    assert_eq!(
        made,
        crate::control::Response::Work {
            reply: Reply::Worktrees {
                worktrees: vec![WorktreeInfo {
                    host,
                    workspace: kept,
                    path: NEW.into(),
                    branch: Some("lane".into()),
                    linked: true,
                    shared_checkout: None,
                }],
            },
        }
    );
    let refused = reply(Err(crate::Error::InvalidBranchName), "bad", cx);
    assert!(
        matches!(&refused, crate::control::Response::Error { code: crate::control::ErrorCode::Failed, message }
            if *message == crate::Error::InvalidBranchName.to_string()),
        "{refused:?}"
    );
}

#[gpui::test]
fn sheprd_worktree_answers_only_after_its_terminal_opens(cx: &mut TestAppContext) {
    sheprd_start(cx, true);
}

#[gpui::test]
fn sheprd_worktree_reports_the_checkout_and_helper_failure(cx: &mut TestAppContext) {
    sheprd_start(cx, false);
}

fn sheprd_start(cx: &mut TestAppContext, succeeds: bool) {
    let (view, cx, id) = window(cx, LINKED, Some(true));
    let answer = KeptAnswer::default();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_kept_workspace(&id, cx);
            view.core_terminals.pause_spawns_for_test();
            let landing = KeptLanding::in_background(
                view.endpoints[0].connection.target.clone(),
                answer.clone(),
                "lane",
            )
            .with_backend(sheprd_backend::WorktreeBackend::SHEPRD);
            view.kept_worktree_done.push(KeptDone::Checkout {
                request: "kept-cli-shell".into(),
                landing: Box::new(landing),
                result: made("lane"),
            });
            view.poll_kept_worktree(window, cx);
            let kept = view.kept_workspace_at(Path::new(NEW)).unwrap();
            assert_eq!(answer.take(), None, "Git finishing is not terminal success");
            let result = if succeeds {
                Ok(sheprd_backend::TerminalInfo {
                    id: sheprd_backend::TerminalId::new("sheprd-test").unwrap(),
                    name: None,
                    title: None,
                    cwd: Some(NEW.into()),
                    foreground: None,
                    reporter: None,
                    state: sheprd_backend::RunState::Running,
                    agent: sheprd_client::protocol::AgentStatus::Unknown,
                    labels: Default::default(),
                })
            } else {
                Err(sheprd_core_client::Error::Refused {
                    method: sheprd_core_client::Method::TerminalRun,
                    kind: None,
                    message: "Run `sheprd host setup`\u{1b}[31m\n".into(),
                })
            };
            view.finish_wanted_for_test(result, window, cx);
            let reply = answer.take().unwrap();
            if succeeds {
                let created = reply.unwrap();
                assert_eq!(created.workspace, kept);
                assert_eq!(created.path, NEW);
                let scope = crate::browser::scope(&view.endpoints[0]);
                assert_eq!(
                    cx.global::<crate::browser::Store>()
                        .in_workspace(&scope, &kept)
                        .count(),
                    1
                );
            } else {
                let Err(KeptNotMade::Refused(message)) = reply else {
                    panic!("{reply:?}")
                };
                assert!(
                    message.contains(NEW) && message.contains("sheprd host setup"),
                    "{message}"
                );
                assert!(!message.chars().any(char::is_control));
                assert!(view.kept_workspace_at(Path::new(NEW)).is_none());
            }
            assert_eq!(answer.take(), None);
            assert_eq!(view.kept_in_front(), Some(id.as_str()));
        })
    });
}
