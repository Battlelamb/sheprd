//! `sheprd worktree create --yes` branches the caller's own repository on
//! the caller's own host, whatever host or workspace the window shows, and
//! changes nothing the person sees.
#![allow(clippy::unwrap_used)]
use super::{Create, Creating, Dialog, advance_creation, find, start_now};
use crate::{
    SheprdWindow,
    browser::Location,
    control::protocol::{Caller, ErrorCode, Response},
    core_terminals::panes::Panes,
    sidebar::layout_tests::fixture_window,
};
use sheprd_backend::{TerminalId, WorktreeBackend};
use sheprd_client::ConnectTarget;

/// A caller outside any Herdr workspace, as a plain terminal is.
fn caller(workspace: Option<&str>) -> Caller {
    Caller {
        workspace_id: workspace.map(str::to_owned),
        ..Caller::default()
    }
}

/// A Git repository on `main` with one commit, in a temporary folder.
fn repository() -> (tempfile::TempDir, String) {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("tools");
    std::fs::create_dir(&folder).unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&folder)
            .args(args)
            .envs([
                ("GIT_AUTHOR_NAME", "t"),
                ("GIT_AUTHOR_EMAIL", "t@t"),
                ("GIT_COMMITTER_NAME", "t"),
                ("GIT_COMMITTER_EMAIL", "t@t"),
                ("GIT_CONFIG_GLOBAL", "/dev/null"),
                ("GIT_CONFIG_NOSYSTEM", "1"),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "a"]);
    let path = folder.display().to_string();
    (temp, path)
}

/// The fixture window with this computer as host 0 and an SSH host
/// "studio" as host 1, and a kept workspace of the repository at `path` on
/// this computer whose tab holds herdr-core terminal `t1`. Returns the
/// workspace's ID.
fn local_workspace(
    view: &mut SheprdWindow,
    path: &str,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<SheprdWindow>,
) -> String {
    view.endpoints[0].connection.target = ConnectTarget::Local;
    view.endpoints.push(crate::endpoint::Endpoint::new(
        "studio".into(),
        "studio".into(),
        ConnectTarget::Ssh {
            target: "studio.invalid".into(),
            session: "default".into(),
        },
        true,
    ));
    view.live.snapshot = None;
    view.live.missing_installation = true;
    view.core_terminals.seed_checkout_for_test(
        path,
        Some(sheprd_vcs::git::Identity {
            branch: Some("main".into()),
            key: format!("{path}/.git"),
            label: "tools".into(),
            linked: false,
            root: path.to_owned(),
        }),
    );
    let terminal = TerminalId::new("t1").unwrap();
    let location = Location::core_terminal(Panes::single(terminal), false);
    view.open_kept_workspace(
        Some("tools"),
        std::path::Path::new(path),
        location,
        window,
        cx,
    )
    .unwrap()
}

fn in_terminal(terminal: &str) -> Caller {
    Caller {
        terminal_id: Some(terminal.into()),
        ..caller(None)
    }
}

/// Polls `creating` until it answers.
fn answer(
    view: &gpui::Entity<SheprdWindow>,
    mut creating: Creating,
    cx: &mut gpui::VisualTestContext,
) -> Response {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let polled = cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                creating.poll_with(|advance| advance_creation(view, advance, cx))
            })
        });
        if let Some(response) = polled {
            return response;
        }
        assert!(std::time::Instant::now() < deadline, "no answer");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A base the repository lacks is refused once Git read it there: proof
/// that the creation went as far as the caller's repository on its host.
fn missing_base() -> Dialog {
    Dialog::Create(Create {
        base: Some("upstream/main".into()),
        backend: Some(WorktreeBackend::CORE),
        ..Default::default()
    })
}

fn read_in_the_repository(response: &Response) {
    let Response::Error { code, message } = response else {
        panic!("not refused: {response:?}");
    };
    assert_eq!(*code, ErrorCode::InvalidRequest, "{message}");
    assert!(message.contains("`upstream/main` in tools"), "{message}");
    assert!(message.contains("Did you mean `main`?"), "{message}");
}

/// The window shows another host than the caller's: the creation still
/// branches the caller's repository on its own host, and the window keeps
/// showing the host the person chose.
#[gpui::test]
fn a_creation_branches_the_callers_host_while_the_window_shows_another(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    let creating = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_workspace(view, &path, window, cx);
            view.selected_endpoint = 1;
            let creating = start_now(view, &in_terminal("t1"), missing_base(), cx).unwrap();
            assert_eq!(view.selected_endpoint, 1, "the window stays on studio");
            creating
        })
    });
    read_in_the_repository(&answer(&view, creating, cx));
    view.read_with(cx, |view, _| assert_eq!(view.selected_endpoint, 1));
}

/// A creation on a host the window does not show starts on herdr-core
/// without the dialog and without switching hosts.
#[gpui::test]
fn a_creation_on_a_host_not_shown_starts_in_the_background(cx: &mut gpui::TestAppContext) {
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_workspace(view, &path, window, cx);
            view.selected_endpoint = 1;
            let creating = start_now(
                view,
                &in_terminal("t1"),
                Dialog::Create(Create {
                    branch: Some("lane".into()),
                    backend: Some(WorktreeBackend::CORE),
                    ..Default::default()
                }),
                cx,
            )
            .unwrap();
            assert!(creating.answer().is_none(), "Git is still running");
            assert_eq!(view.selected_endpoint, 1);
            assert!(view.menu.page.is_none(), "no dialog opens");
        })
    });
}

/// The window shows no workspace and never read the caller's tab: the
/// caller's terminal is found from the saved tabs, and creation works.
#[gpui::test]
fn the_callers_terminal_is_found_when_the_window_shows_no_workspace(cx: &mut gpui::TestAppContext) {
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    let creating = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let id = local_workspace(view, &path, window, cx);
            view.leave_kept_workspace();
            view.forget_core_tabs_for_test();
            let caller = in_terminal("t1");
            assert!(find(view, &caller).is_err(), "the window lost the tab");
            assert!(view.adopt_core_terminal("t1", cx));
            assert!(!view.adopt_core_terminal("t404", cx), "no such tab");
            assert_eq!(find(view, &caller).ok().unwrap().workspace.id, id);
            start_now(view, &caller, missing_base(), cx).unwrap()
        })
    });
    read_in_the_repository(&answer(&view, creating, cx));
}

/// `--cwd` names the repository even when the caller is in no workspace
/// the window knows and the window shows none: a local caller's folder is
/// on this computer.
#[gpui::test]
fn cwd_works_when_the_window_shows_no_workspace(cx: &mut gpui::TestAppContext) {
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    let creating = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_workspace(view, &path, window, cx);
            view.leave_kept_workspace();
            view.forget_core_tabs_for_test();
            view.live.missing_installation = false;
            view.selected_endpoint = 1;
            let with_cwd = || {
                Dialog::Create(Create {
                    cwd: Some(path.clone()),
                    base: Some("upstream/main".into()),
                    backend: Some(WorktreeBackend::CORE),
                    ..Default::default()
                })
            };
            // Without `--cwd`, a caller outside every workspace has nothing
            // to branch.
            assert!(start_now(view, &in_terminal("t9"), missing_base(), cx).is_err());
            start_now(view, &in_terminal("t9"), with_cwd(), cx).unwrap();
            start_now(view, &caller(None), with_cwd(), cx).unwrap()
        })
    });
    read_in_the_repository(&answer(&view, creating, cx));
    view.read_with(cx, |view, _| assert_eq!(view.selected_endpoint, 1));
}

/// Herdr 1 answers through the shown host's connection only: asking it for
/// a worktree on another host is refused with what to do instead.
#[gpui::test]
fn herdr_1_is_refused_on_a_host_not_shown(cx: &mut gpui::TestAppContext) {
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    let creating = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_workspace(view, &path, window, cx);
            view.selected_endpoint = 1;
            start_now(
                view,
                &in_terminal("t1"),
                Dialog::Create(Create {
                    backend: Some(WorktreeBackend::HERDR),
                    ..Default::default()
                }),
                cx,
            )
        })
    });
    let refused = match creating {
        Err(refused) => refused,
        Ok(creating) => answer(&view, creating, cx),
    };
    let Response::Error { code, message } = refused else {
        panic!("not refused: {refused:?}");
    };
    assert_eq!(code, ErrorCode::Unsupported);
    assert!(message.contains("--backend herdr-core"), "{message}");
}

/// A terminal in no saved tab has no window of its own, yet `--cwd` still
/// finds one to create in: the window lookup does not refuse it first.
#[gpui::test]
fn cwd_finds_a_window_for_a_terminal_in_no_tab(cx: &mut gpui::TestAppContext) {
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_workspace(view, &path, window, cx);
            view.leave_kept_workspace();
            view.live.missing_installation = false;
        })
    });
    let caller = in_terminal("t9");
    let with_cwd = Dialog::Create(Create {
        cwd: Some(path.clone()),
        ..Default::default()
    });
    // Outside the window's own update, as the control socket asks.
    gpui::TestAppContext::update(cx, |cx| {
        assert!(super::super::super::window_for(&caller, cx).is_err());
        assert!(super::creation_window(&caller, &missing_base(), cx).is_err());
        let found = super::creation_window(&caller, &with_cwd, cx).unwrap();
        assert_eq!(found.entity(cx).unwrap(), view);
    });
}

fn on_host(host: &str, base: Option<&str>, backend: Option<WorktreeBackend>) -> Dialog {
    Dialog::Create(Create {
        host: Some(host.into()),
        base: base.map(str::to_owned),
        backend,
        ..Default::default()
    })
}

/// `--host` names another host: `--base` is read in the caller's
/// repository first, then the worktree goes there. A host the caller is
/// already on is no dispatch at all.
#[gpui::test]
fn another_host_reads_the_base_here_before_going_there(cx: &mut gpui::TestAppContext) {
    use super::CreateNowStep;
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    let creating = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_workspace(view, &path, window, cx);
            let caller = in_terminal("t1");
            let own = view.endpoints[0].label.clone();
            let here = start_now(
                view,
                &caller,
                on_host(&own, Some("upstream/main"), None),
                cx,
            )
            .unwrap();
            assert!(matches!(
                &here.0,
                Some(CreateNowStep::Resolving { pending, .. }) if pending.elsewhere.is_none()
            ));
            let there = start_now(
                view,
                &caller,
                on_host("studio", Some("upstream/main"), None),
                cx,
            )
            .unwrap();
            assert!(matches!(
                &there.0,
                Some(CreateNowStep::Resolving { pending, .. }) if pending.elsewhere.is_some()
            ));
            there
        })
    });
    read_in_the_repository(&answer(&view, creating, cx));
}

/// An unknown host is refused naming the window's hosts, and another host
/// takes only herdr-core.
#[gpui::test]
fn another_host_must_be_known_and_take_herdr_core(cx: &mut gpui::TestAppContext) {
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_workspace(view, &path, window, cx);
            let caller = in_terminal("t1");
            let Err(Response::Error { code, message }) =
                start_now(view, &caller, on_host("nowhere", None, None), cx)
            else {
                panic!("an unknown host is refused");
            };
            assert_eq!(code, ErrorCode::NotFound);
            assert!(message.contains("studio (studio)"), "{message}");
            let Err(Response::Error { code, message }) = start_now(
                view,
                &caller,
                on_host("studio", None, Some(WorktreeBackend::TMUX)),
                cx,
            ) else {
                panic!("tmux on another host is refused");
            };
            assert_eq!(code, ErrorCode::Unsupported);
            assert!(message.contains("herdr-core"), "{message}");
            let refused = super::dialog(view, &caller, on_host("studio", None, None), window, cx);
            assert!(
                matches!(&refused, Response::Error { code: ErrorCode::InvalidRequest, message } if message.contains("--yes")),
                "{refused:?}"
            );
            assert!(view.menu.page.is_none(), "no dialog opens");
            // Without --base, the commit the caller's own worktree has
            // checked out is read here first, not the main checkout's HEAD.
            let headless = start_now(view, &caller, on_host("studio", None, None), cx).unwrap();
            assert!(matches!(
                &headless.0,
                Some(super::CreateNowStep::Resolving { pending, .. })
                    if pending.elsewhere.is_some() && pending.base.is_none()
            ));
        })
    });
}

/// What a dispatch made on another host is kept there in the background,
/// with a herdr-core shell, while the window stays on the host it shows.
#[gpui::test]
fn a_worktree_made_on_another_host_is_kept_there_in_the_background(cx: &mut gpui::TestAppContext) {
    use super::{CreateNowStep, elsewhere};
    let (_temp, path) = repository();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let own = local_workspace(view, &path, window, cx);
            view.focus_kept_workspace(&own, cx);
            let made = "/home/me/.herdr/worktrees/tools/lane";
            let dispatching = elsewhere::Dispatching::finished_for_test(
                view,
                1,
                Ok(crate::dispatch::Dispatched::Kept {
                    endpoint_id: "studio".into(),
                    host_identity: "studio.invalid".into(),
                    path: made.into(),
                    label: None,
                    checkout: None,
                }),
            );
            let mut creating = Creating(Some(CreateNowStep::Elsewhere(Box::new(dispatching))));
            assert!(
                creating
                    .poll_with(|advance| advance_creation(view, advance, cx))
                    .is_none(),
                "waits for the shell"
            );
            assert!(matches!(creating.0, Some(CreateNowStep::Creating(_))));
            let scope = crate::browser::scope(&view.endpoints[1]);
            assert!(
                view.kept_workspace_in(&scope, std::path::Path::new(made), cx)
                    .is_some()
            );
            assert_eq!(view.selected_endpoint, 0);
            assert_eq!(view.kept_in_front(), Some(own.as_str()));
        })
    });
}
