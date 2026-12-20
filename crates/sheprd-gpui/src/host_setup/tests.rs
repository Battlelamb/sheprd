#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{
    Answer, HostRow, Progress, Read, Row, Run, Stage,
    flow::{advance, ask_sign_ins, settle_check},
    install::clone_script,
    plan::{self, Cell, Item, Method, Need, Repo, Wanted},
    survey::{self, RepoState, Survey},
};
use crate::{automations::Machine, cloud_setup::Agent, teleport::Host};
use sheprd_client::ConnectTarget;
#[cfg(unix)]
use std::process::Command;
use std::sync::{Arc, atomic::AtomicBool};

fn repo(path: &str, url: &str) -> Repo {
    Repo {
        path: path.to_owned(),
        url: url.to_owned(),
    }
}

#[test]
fn a_report_reads_every_fact_and_skips_the_rest() {
    let report = "system\tLinux x86_64\n\
                  tool\tgit\ntool\tcurl\ntool\tmise\n\
                  core\n\
                  agent\tclaude\nagent\tcodex\nagent\tnope\n\
                  signed\tclaude\n\
                  repo\t0\tpresent\tgit@github.com:o/a.git\n\
                  repo\t1\tmissing\n\
                  repo\t2\toccupied\n\
                  repo\tx\tmissing\n\
                  something new\n";
    let survey = survey::parse(report);
    assert_eq!(survey.system, "Linux x86_64");
    assert!(survey.tools.git && survey.tools.curl && survey.tools.mise);
    assert!(!survey.tools.npm);
    assert!(survey.core);
    assert!(!survey.chats);
    assert_eq!(survey.agents, [Agent::Claude, Agent::Codex]);
    assert_eq!(survey.signed_in, [Agent::Claude]);
    assert_eq!(
        survey.repos,
        [
            (
                0,
                RepoState::Present {
                    url: Some("git@github.com:o/a.git".into())
                }
            ),
            (1, RepoState::Missing),
            (2, RepoState::Occupied),
        ]
    );
}

#[test]
fn this_computer_wants_its_agents_and_its_remote_repositories() {
    let survey = Survey {
        agents: vec![Agent::OpenCode, Agent::Claude],
        found: vec![
            repo("code/b", "git@github.com:o/b.git"),
            repo("code/a", "https://github.com/o/a"),
            repo("code/local", "/srv/git/local.git"),
            repo("code/a", "https://github.com/o/a"),
        ],
        ..Survey::default()
    };
    let wanted = Wanted::from_local(&survey);
    assert_eq!(wanted.agents, [Agent::Claude, Agent::OpenCode]);
    assert_eq!(
        wanted.repos,
        [
            repo("code/a", "https://github.com/o/a"),
            repo("code/b", "git@github.com:o/b.git"),
        ]
    );
}

#[test]
fn a_remote_s_credentials_never_reach_another_host() {
    use plan::without_credentials as clean;
    assert_eq!(
        clean("https://user:tok@github.com/o/a.git"),
        "https://github.com/o/a.git"
    );
    assert_eq!(
        clean("https://ghp_token@github.com/o/a"),
        "https://github.com/o/a"
    );
    assert_eq!(
        clean("ssh://git:secret@host:22/o/a"),
        "ssh://git@host:22/o/a"
    );
    assert_eq!(clean("ssh://git@host/o/a"), "ssh://git@host/o/a");
    assert_eq!(clean("git@github.com:o/a.git"), "git@github.com:o/a.git");
    assert_eq!(
        clean("https://github.com/o/a@b"),
        "https://github.com/o/a@b"
    );
    let survey = Survey {
        found: vec![repo("code/a", "https://x:tok@github.com/o/a")],
        ..Survey::default()
    };
    assert_eq!(
        Wanted::from_local(&survey).repos,
        [repo("code/a", "https://github.com/o/a")]
    );
}

#[test]
fn a_host_gets_what_it_lacks_with_how_it_installs() {
    let wanted = Wanted {
        agents: vec![Agent::Claude, Agent::Codex, Agent::Gemini],
        repos: vec![
            repo("code/a", "git@github.com:o/a.git"),
            repo("code/b", "https://github.com/o/b"),
            repo("code/c", "https://github.com/o/c"),
        ],
    };
    let mut survey = Survey {
        chats: true,
        agents: vec![Agent::Claude],
        repos: vec![
            // The same repository, written another way.
            (
                0,
                RepoState::Present {
                    url: Some("https://github.com/o/a".into()),
                },
            ),
            (
                1,
                RepoState::Present {
                    url: Some("https://github.com/someone/else".into()),
                },
            ),
        ],
        ..Survey::default()
    };
    survey.tools.curl = true;
    survey.tools.git = true;
    survey.tools.npm = true;
    let cells = plan::plan(&wanted, &survey);
    assert_eq!(
        cells,
        [
            (Item::Core, Cell::Install(Method::Pinned)),
            (Item::Chats, Cell::Have),
            (Item::Agent(Agent::Claude), Cell::Have),
            (Item::Agent(Agent::Codex), Cell::Install(Method::Npm)),
            (Item::Agent(Agent::Gemini), Cell::Install(Method::Npm)),
            (Item::Repo(0), Cell::Have),
            (Item::Repo(1), Cell::Blocked(Need::Folder)),
            (Item::Repo(2), Cell::Install(Method::Clone)),
        ]
    );
    survey.tools = Default::default();
    let bare = plan::plan(&wanted, &survey);
    assert!(bare.contains(&(Item::Core, Cell::Blocked(Need::Curl))));
    assert!(bare.contains(&(Item::Agent(Agent::Codex), Cell::Blocked(Need::NodeOrMise))));
    assert!(bare.contains(&(Item::Repo(2), Cell::Blocked(Need::Git))));
}

#[test]
fn only_agents_on_the_host_without_a_sign_in_are_asked_for() {
    let wanted = Wanted {
        agents: vec![Agent::Claude, Agent::Codex, Agent::Gemini, Agent::OpenCode],
        repos: Vec::new(),
    };
    let survey = Survey {
        agents: vec![Agent::Claude, Agent::Codex],
        signed_in: vec![Agent::Codex],
        ..Survey::default()
    };
    // Gemini installed now; OpenCode failed to.
    let asked = plan::sign_ins(&wanted, &survey, &[Agent::Gemini]);
    assert_eq!(asked, [Agent::Claude, Agent::Gemini]);
}

fn host(label: &str, survey: Survey, rows: Vec<Row>) -> HostRow {
    HostRow {
        machine: Machine::Ssh(label.to_owned()),
        label: label.to_owned(),
        endpoint: label.to_owned(),
        scope: crate::browser::Scope::endpoint(label),
        target: ConnectTarget::Local,
        host: Host::new(&ConnectTarget::Local).unwrap(),
        read: Read::Ready(survey),
        rows,
        installing: false,
        installed: true,
    }
}

fn run(hosts: Vec<HostRow>) -> Run {
    Run {
        id: 1,
        stage: Stage::Installing,
        wanted: Some(Wanted {
            agents: vec![Agent::Claude, Agent::Codex],
            repos: Vec::new(),
        }),
        local_failed: None,
        hosts,
        sign_ins: Vec::new(),
        current: 0,
        cancelled: Arc::new(AtomicBool::new(false)),
        tasks: Vec::new(),
    }
}

#[test]
fn sign_ins_go_one_at_a_time_and_skip_a_whole_host() {
    let installed = Row {
        item: Item::Agent(Agent::Codex),
        cell: Cell::Install(Method::Npm),
        picked: true,
        progress: Progress::Done,
    };
    let has_claude = Survey {
        agents: vec![Agent::Claude],
        ..Survey::default()
    };
    let mut run = run(vec![
        host("one", has_claude.clone(), vec![installed.clone()]),
        host("two", has_claude, Vec::new()),
    ]);
    ask_sign_ins(&mut run);
    assert_eq!(run.stage, Stage::SignIn);
    let asked: Vec<(usize, Agent)> = run.sign_ins.iter().map(|s| (s.host, s.agent)).collect();
    assert_eq!(
        asked,
        [(0, Agent::Claude), (0, Agent::Codex), (1, Agent::Claude)]
    );
    assert_eq!(run.asking().map(|s| s.agent), Some(Agent::Claude));

    // Skipping the rest of host one lands on host two.
    let current = run.current;
    for (index, sign_in) in run.sign_ins.iter_mut().enumerate() {
        if index >= current && sign_in.host == 0 {
            sign_in.answer = Answer::Skipped;
        }
    }
    advance(&mut run);
    assert_eq!(run.asking().map(|s| s.host), Some(1));
    run.sign_ins[run.current].answer = Answer::Signed;
    advance(&mut run);
    assert_eq!(run.stage, Stage::Done);
    assert!(run.asking().is_none());
}

#[test]
fn a_setup_with_nothing_to_sign_in_is_done() {
    let signed = Survey {
        agents: vec![Agent::Claude, Agent::Codex],
        signed_in: vec![Agent::Claude, Agent::Codex],
        ..Survey::default()
    };
    let mut run = run(vec![host("one", signed, Vec::new())]);
    ask_sign_ins(&mut run);
    assert_eq!(run.stage, Stage::Done);
    assert!(run.sign_ins.is_empty());
}

#[test]
fn the_clone_quotes_the_folder_and_remote_and_never_prompts() {
    let script = clone_script(&repo("code/it's", "git@github.com:o/a.git"));
    assert!(script.contains(r#"dir="$HOME"/'code/it'\''s'"#), "{script}");
    assert!(
        script.contains("git clone -- 'git@github.com:o/a.git'"),
        "{script}"
    );
    assert!(script.contains("GIT_TERMINAL_PROMPT=0"), "{script}");
}

/// A home of its own with one repository at `code/app`, a linked worktree
/// of it, and a folder that is not a checkout.
#[cfg(unix)]
fn home_with_a_repository() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    // Git reports resolved paths, so the home is too, as a real one is.
    let home = dir.path().canonicalize().unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .env("HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
    };
    let main = home.join("code/app");
    std::fs::create_dir_all(&main).unwrap();
    let main = main.to_str().unwrap();
    git(&["init", "-q", main]);
    git(&[
        "-C",
        main,
        "remote",
        "add",
        "origin",
        "git@github.com:o/app.git",
    ]);
    git(&[
        "-C",
        main,
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "one",
    ]);
    let linked = home.join("trees/app-feature");
    git(&[
        "-C",
        main,
        "worktree",
        "add",
        "-q",
        linked.to_str().unwrap(),
    ]);
    std::fs::create_dir_all(home.join("code/taken")).unwrap();
    (dir, home)
}

/// The host script, run by `/bin/sh` in a home of its own, reports the
/// state of each repository it is asked about.
#[cfg(unix)]
#[test]
fn the_survey_script_runs_in_a_shell() {
    let (_dir, home) = home_with_a_repository();
    let asked = [
        repo("code/app", "https://github.com/o/app"),
        repo("code/missing", "https://github.com/o/missing"),
        repo("code/taken", "https://github.com/o/taken"),
    ];
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("set -eu\n{}", survey::script(&asked)))
        .env("HOME", &home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let survey = survey::parse(&String::from_utf8_lossy(&output.stdout));
    assert!(!survey.system.is_empty());
    assert!(survey.tools.git);
    assert_eq!(
        survey.repos,
        [
            (
                0,
                RepoState::Present {
                    url: Some("git@github.com:o/app.git".into())
                }
            ),
            (1, RepoState::Missing),
            (2, RepoState::Occupied),
        ]
    );
}

/// This computer is read without a shell: a linked worktree's folder names
/// its main checkout, a folder outside the home names nothing.
#[cfg(unix)]
#[test]
fn this_computer_finds_the_repository_behind_a_worktree() {
    let (_dir, home) = home_with_a_repository();
    let local = Host::new(&ConnectTarget::Local).unwrap();
    let stop = AtomicBool::new(false);
    let repo_of = |home: &std::path::Path, folder: &std::path::Path| {
        super::local::repo_of(&local, home, folder, &stop)
    };
    let found = repo_of(&home, &home.join("trees/app-feature"));
    assert_eq!(found, Some(repo("code/app", "git@github.com:o/app.git")));
    assert_eq!(repo_of(&home, &home.join("code/taken")), None);
    let other_home = tempfile::tempdir().unwrap();
    assert_eq!(repo_of(other_home.path(), &home.join("code/app")), None);
}

#[test]
fn a_check_that_lands_after_a_skip_changes_nothing_else() {
    let mut setup = run(vec![host("one", Survey::default(), Vec::new())]);
    setup.stage = Stage::SignIn;
    let ask = |agent| super::SignIn {
        host: 0,
        agent,
        answer: Answer::Asked,
    };
    setup.sign_ins = vec![ask(Agent::Claude), ask(Agent::Codex), ask(Agent::Gemini)];
    setup.sign_ins[0].answer = Answer::Checking;
    // Skipped while its check ran: the setup moves to the second.
    setup.sign_ins[0].answer = Answer::Skipped;
    advance(&mut setup);
    assert_eq!(setup.current, 1);
    settle_check(&mut setup, 0, true);
    assert_eq!(setup.current, 1);
    assert_eq!(setup.sign_ins[0].answer, Answer::Skipped);
    // A check of the one asked now moves on once signed.
    setup.sign_ins[1].answer = Answer::Checking;
    settle_check(&mut setup, 1, false);
    assert_eq!(
        (setup.current, setup.sign_ins[1].answer),
        (1, Answer::NotYet)
    );
    setup.sign_ins[1].answer = Answer::Checking;
    settle_check(&mut setup, 1, true);
    assert_eq!(setup.current, 2);
}

#[test]
fn a_host_that_could_not_be_read_counts_as_a_failure() {
    let mut unread = host("two", Survey::default(), Vec::new());
    unread.read = Read::Failed(Arc::new(sheprd_client::Error::ScriptCancelled));
    let done = Row {
        item: Item::Core,
        cell: Cell::Install(Method::Pinned),
        picked: true,
        progress: Progress::Done,
    };
    let setup = run(vec![host("one", Survey::default(), vec![done]), unread]);
    assert_eq!(super::view::tally(&setup), (1, 1));
}

/// Unticking an item leaves it out; confirming runs the rest, and with
/// nothing to sign in to, the setup ends. Both items fail without touching
/// this computer: herdr-core refuses it, and the repository is not one the
/// setup knows.
#[gpui::test]
fn confirming_installs_only_the_ticked_items(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| super::HostSetupWindow::new(window, None, cx));
    let row = |item| Row {
        item,
        cell: Cell::Install(Method::Pinned),
        picked: true,
        progress: Progress::Idle,
    };
    view.update(cx, |view, cx| {
        let mut setup = run(vec![host(
            "one",
            Survey::default(),
            vec![row(Item::Core), row(Item::Repo(99)), row(Item::Chats)],
        )]);
        setup.stage = Stage::Review;
        setup.hosts[0].installed = false;
        view.run = Some(setup);
        // The third is unticked and stays out.
        view.toggle(0, 2, cx);
        view.confirm(cx);
        let run = view.run.as_ref().unwrap();
        assert_eq!(run.stage, Stage::Installing);
        assert!(matches!(run.hosts[0].rows[2].progress, Progress::Idle));
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        let run = view.run.as_ref().unwrap();
        assert_eq!(run.stage, Stage::Done);
        let rows = &run.hosts[0].rows;
        assert!(matches!(rows[0].progress, Progress::Failed(_)));
        assert!(matches!(rows[1].progress, Progress::Failed(_)));
        assert!(matches!(rows[2].progress, Progress::Idle));
    });
}

/// A sign-in no main window can open says so in the setup window, and
/// stays the one asked for.
#[gpui::test]
fn a_sign_in_with_no_main_window_says_it_did_not_open(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| super::HostSetupWindow::new(window, None, cx));
    view.update(cx, |view, cx| {
        let mut setup = run(vec![host("one", Survey::default(), Vec::new())]);
        setup.stage = Stage::SignIn;
        setup.sign_ins = vec![super::SignIn {
            host: 0,
            agent: Agent::Claude,
            answer: Answer::Asked,
        }];
        view.run = Some(setup);
        view.open_sign_in(cx);
        let run = view.run.as_ref().unwrap();
        assert_eq!(
            run.asking().map(|asking| asking.answer),
            Some(Answer::NotOpened)
        );
    });
}

#[cfg(unix)]
#[test]
fn setup_offers_a_daemon_build_when_only_legacy_chat_helpers_are_installed() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".herdr/bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Keep the developer's system helpers and app bundles out of the survey.
    for tool in ["uname", "grep"] {
        std::os::unix::fs::symlink(format!("/usr/bin/{tool}"), bin.join(tool)).unwrap();
    }
    let script = survey::script(&[]).replace("\"/Applications/", "\"$HOME/Applications/");
    let program = bin.join("sheprd-acp");
    for (help, expected) in [
        ("sheprd-acp multiplex", Cell::Install(Method::Bundled)),
        ("sheprd-acp daemon [serve]", Cell::Have),
    ] {
        std::fs::write(
            &program,
            format!("#!/bin/sh\ncase $1 in --version) echo 0.1.0;; --help) echo '{help}';; *) exit 1;; esac\n"),
        ).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new("/bin/sh")
            .args(["-ec", &script])
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report = survey::parse(&String::from_utf8_lossy(&output.stdout));
        assert!(plan::plan(&Wanted::default(), &report).contains(&(Item::Chats, expected)));
    }
}
