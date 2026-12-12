#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

mod ownership;

/// The agent exits at once on TERM, but leaves a tool behind that ignores
/// it; stopping the chat must still end the tool.
#[test]
fn stopping_ends_a_tool_that_ignores_term_after_the_agent_exits() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("tool.pid");
    // A subshell's $$ is the original shell's PID. Start another shell so
    // the test watches the tool that actually ignores TERM.
    let script = r#"sh -c 'trap "" TERM; echo $$ > tool.pid; exec sleep 30' & exec sleep 30"#;
    let spawned = spawn(
        &OsString::from("/bin/sh"),
        &[OsString::from("-c"), OsString::from(script)],
        &[],
        dir.path(),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let tool = loop {
        if let Ok(text) = std::fs::read_to_string(&pid_file)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            break rustix::process::Pid::from_raw(pid).unwrap();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the tool never started"
        );
        thread::sleep(POLL);
    };
    assert_ne!(
        tool,
        rustix::process::Pid::from_child(&spawned.process.lock())
    );
    spawned.process.stop();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while rustix::process::test_kill_process(tool).is_ok() {
        assert!(
            std::time::Instant::now() < deadline,
            "the tool outlived its chat"
        );
        thread::sleep(POLL);
    }
}

#[cfg(unix)]
#[test]
fn the_agent_gets_the_environment_it_was_started_with() {
    use std::io::Read as _;

    let dir = tempfile::tempdir().unwrap();
    let mut spawned = spawn(
        &OsString::from("/bin/sh"),
        &[
            OsString::from("-c"),
            OsString::from("printf %s \"$HERDR_ACP_TEST\""),
        ],
        &[("HERDR_ACP_TEST", "1")],
        dir.path(),
    )
    .unwrap();
    let mut seen = String::new();
    spawned.output.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, "1");
}

#[cfg(unix)]
#[test]
fn the_agent_never_gets_the_terminals_resume_token() {
    use std::io::Read as _;

    let dir = tempfile::tempdir().unwrap();
    let mut spawned = spawn(
        &OsString::from("/bin/sh"),
        &[
            OsString::from("-c"),
            OsString::from("printf %s \"${OSC7577_TOKEN-unset}\""),
        ],
        &[(crate::resume::TOKEN_ENV, "abcdefghijklmnopqrstuvwxyz")],
        dir.path(),
    )
    .unwrap();
    let mut seen = String::new();
    spawned.output.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, "unset");
}
