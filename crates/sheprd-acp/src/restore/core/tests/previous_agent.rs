//! A restore must not resume a session while the agent it was last given,
//! or a tool in that agent's process group, may still be at work.
use super::*;
use std::ffi::OsString;

fn spawned(script: &str) -> crate::process::Spawned {
    let dir = tempfile::tempdir().unwrap();
    crate::process::spawn(
        &OsString::from("/bin/sh"),
        &["-c".into(), script.into()],
        &[],
        dir.path(),
    )
    .unwrap()
}

#[test]
fn an_unknown_previous_agent_refuses_the_restore() {
    let dir = tempfile::tempdir().unwrap();
    assert!(previous_agent_gone(dir.path(), &ID.parse().unwrap()).is_err());
}

#[test]
fn a_live_agent_is_not_gone_and_an_ended_one_is() {
    let dir = tempfile::tempdir().unwrap();
    let id: EndpointId = ID.parse().unwrap();
    let agent = spawned("exec sleep 30");
    agent_started(dir.path(), &id, agent.process.id()).unwrap();
    assert!(!previous_agent_gone(dir.path(), &id).unwrap());
    agent.process.stop();
    assert!(previous_agent_gone(dir.path(), &id).unwrap());
    agent_ended(dir.path(), &id);
    assert!(previous_agent_gone(dir.path(), &id).is_err());
}

#[test]
fn a_tool_left_in_the_agents_group_keeps_the_agent_from_being_gone() {
    let id: EndpointId = ID.parse().unwrap();
    let dir = tempfile::tempdir().unwrap();
    // AgentProcess::wait cleans up the whole group. Own both children directly
    // to simulate a lost supervisor and reap each member independently.
    use std::os::unix::process::CommandExt as _;
    let mut sleep = sheprd_client::new_command("sleep");
    sleep.arg("30").process_group(0);
    let mut agent = sleep.spawn().unwrap();
    agent_started(dir.path(), &id, agent.id()).unwrap();
    let mut tool = sleep
        .process_group(agent.id().try_into().unwrap())
        .spawn()
        .unwrap();
    agent.kill().unwrap();
    agent.wait().unwrap();
    let gone_with_live_tool = previous_agent_gone(dir.path(), &id);
    tool.kill().unwrap();
    tool.wait().unwrap();
    assert!(!gone_with_live_tool.unwrap());
    assert!(previous_agent_gone(dir.path(), &id).unwrap());
}
