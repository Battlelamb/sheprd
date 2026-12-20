#![allow(clippy::unwrap_used)]
use super::*;

fn message(resolved: Resolved) -> String {
    match resolved.unwrap_err() {
        Response::Error { message, .. } => message,
        other => panic!("not an error: {other:?}"),
    }
}

#[test]
fn a_folder_holds_itself_and_what_is_below_it_only() {
    assert!(holds("/src/tools", "/src/tools"));
    assert!(holds("/src/tools/", "/src/tools/app"));
    assert!(holds("C:\\src\\tools", "C:\\src\\tools\\app"));
    assert!(!holds("/src/tools", "/src/tools-old"));
    assert!(!holds("/src/tools", "/src"));
    assert!(!holds("", "/src"));
}

#[test]
fn a_found_base_is_its_revision() {
    assert_eq!(
        answer(
            Ok(Base::Found("refs/heads/main".into())),
            "main",
            "tools",
            "/src/tools"
        )
        .unwrap(),
        "refs/heads/main"
    );
}

#[test]
fn a_missing_base_names_the_repository_the_branch_meant_and_cwd() {
    let text = message(answer(
        Ok(Base::Missing {
            local: Some("main".into()),
        }),
        "upstream/main",
        "tools",
        "/src/tools",
    ));
    assert!(
        text.contains("`upstream/main` in tools (/src/tools)"),
        "{text}"
    );
    assert!(text.contains("Did you mean `main`?"), "{text}");
    assert!(text.contains("--cwd"), "{text}");
    let text = message(answer(
        Ok(Base::Missing { local: None }),
        "staging",
        "tools",
        "/src/tools",
    ));
    assert!(!text.contains("Did you mean"), "{text}");
}

/// `--yes --base` with a name the repository lacks is refused once Git has
/// read it there, naming the repository and the local branch it meant,
/// before Git is asked for a worktree.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[gpui::test]
fn a_missing_base_is_refused_after_reading_the_repository(cx: &mut gpui::TestAppContext) {
    use crate::{browser::Location, core_terminals::panes::Panes};
    use sheprd_backend::TerminalId;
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
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    let mut creating = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Local;
            view.live.snapshot = None;
            view.live.missing_installation = true;
            view.core_terminals.seed_checkout_for_test(
                &path,
                Some(sheprd_vcs::git::Identity {
                    branch: Some("main".into()),
                    key: format!("{path}/.git"),
                    label: "tools".into(),
                    linked: false,
                    root: path.clone(),
                }),
            );
            let terminal = TerminalId::new("t-base").unwrap();
            let location = Location::core_terminal(Panes::single(terminal.clone()), false);
            let id = view
                .open_kept_workspace(Some("tools"), &folder, location, window, cx)
                .unwrap();
            let scope = crate::browser::scope(&view.endpoints[0]);
            let tab = cx
                .global::<crate::browser::Store>()
                .in_workspace(&scope, &id)
                .next()
                .unwrap()
                .id;
            view.core_terminals
                .show_for_test(tab, Panes::single(terminal), false, Vec::new());
            view.core_terminals.place_for_test(tab, scope, &id);
            let caller = crate::control::protocol::Caller {
                pane_id: None,
                workspace_id: None,
                daemon_socket: None,
                window: None,
                terminal_id: Some("t-base".into()),
                via: None,
            };
            super::super::start_now(
                view,
                &caller,
                super::super::Dialog::Create(super::super::Create {
                    base: Some("upstream/main".into()),
                    ..Default::default()
                }),
                cx,
            )
            .unwrap()
        })
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let response = loop {
        let polled = cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                creating.poll_with(|advance| super::super::advance_creation(view, advance, cx))
            })
        });
        if let Some(response) = polled {
            break response;
        }
        assert!(std::time::Instant::now() < deadline, "no answer");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let Response::Error { code, message } = response else {
        panic!("not refused: {response:?}");
    };
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert!(message.contains("`upstream/main` in tools"), "{message}");
    assert!(message.contains("Did you mean `main`?"), "{message}");
}

#[gpui::test]
fn immediate_create_waits_for_git_discovery(cx: &mut gpui::TestAppContext) {
    discovery(cx, ProbeResult::Checkout);
}

#[gpui::test]
fn git_discovery_rejects_a_plain_folder(cx: &mut gpui::TestAppContext) {
    discovery(cx, ProbeResult::PlainFolder);
}

#[gpui::test]
fn git_discovery_cannot_branch_a_replacement_host(cx: &mut gpui::TestAppContext) {
    discovery(cx, ProbeResult::Replaced);
}

enum ProbeResult {
    Checkout,
    PlainFolder,
    Replaced,
}

fn discovery(cx: &mut gpui::TestAppContext, result: ProbeResult) {
    use super::super::{Create, CreateNowStep, Dialog, advance_creation, start_now};
    use crate::control::protocol::Caller;
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Local;
            let scope = crate::browser::scope(&view.endpoints[0]);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().display().to_string();
            let id = view
                .keep_workspace_in(&scope, None, Some(dir.path()), cx)
                .unwrap();
            view.focus_kept_workspace(&id, cx);
            let caller = Caller {
                pane_id: None,
                workspace_id: None,
                daemon_socket: None,
                window: None,
                terminal_id: None,
                via: None,
            };
            let request = || {
                Dialog::Create(Create {
                    cwd: Some(path.clone()),
                    base: Some("main".into()),
                    ..Default::default()
                })
            };
            let mut creating = start_now(view, &caller, request(), cx).unwrap();
            assert!(
                creating
                    .poll_with(|step| advance_creation(view, step, cx))
                    .is_none()
            );
            assert!(matches!(creating.0, Some(CreateNowStep::Discovering(_))));
            let identity =
                (!matches!(result, ProbeResult::PlainFolder)).then(|| sheprd_vcs::git::Identity {
                    branch: Some("main".into()),
                    key: format!("{path}/.git"),
                    label: "tools".into(),
                    linked: false,
                    root: path.clone(),
                });
            view.core_terminals.seed_checkout_for_test(&path, identity);
            view.refresh_core_session(cx);
            if matches!(result, ProbeResult::Replaced) {
                view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Ssh {
                    target: "replacement.invalid".into(),
                    session: "default".into(),
                };
            }
            let reply = creating.poll_with(|step| advance_creation(view, step, cx));
            match result {
                ProbeResult::Checkout => {
                    assert!(reply.is_none());
                    assert!(matches!(
                        creating.0,
                        Some(CreateNowStep::Resolving { pending, .. }) if pending.id == id
                    ));
                }
                ProbeResult::PlainFolder => {
                    let known = start_now(view, &caller, request(), cx).unwrap_err();
                    assert!(matches!(
                        known,
                        Response::Error {
                            code: ErrorCode::InvalidRequest,
                            ..
                        }
                    ));
                    assert_eq!(reply, Some(known));
                }
                ProbeResult::Replaced => assert!(matches!(
                    reply,
                    Some(Response::Error {
                        code: ErrorCode::NotFound,
                        ..
                    })
                )),
            }
        })
    });
}
