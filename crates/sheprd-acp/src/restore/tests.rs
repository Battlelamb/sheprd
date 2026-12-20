use super::*;

mod closure;
mod core;
mod switch;

/// `path` made absolute on this platform: Windows needs a drive.
fn abs(path: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:{path}"))
    } else {
        PathBuf::from(path)
    }
}

const ENDPOINT: &str = "0123456789abcdef0123456789abcdef";

fn target() -> Target {
    Target {
        pane: "w1:p2".to_owned(),
        socket: abs("/home/me/.config/herdr/herdr.sock"),
    }
}

fn builtin(args: Vec<std::ffi::OsString>) -> AgentChoice {
    AgentChoice::Builtin {
        agent: Agent::Codex,
        args,
    }
}

#[test]
fn a_chat_keeps_its_latest_session_until_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint: EndpointId = ENDPOINT.parse().unwrap();
    let keeper = Keeper::new(
        Some(dir.path().to_owned()),
        Some(&target()),
        Some(&endpoint),
        &builtin(Vec::new()),
        true,
        &abs("/work"),
    )
    .unwrap();
    keeper.opened("first");
    keeper.opened("second");
    let records = restore::list(dir.path(), None).records;
    assert_eq!(records.len(), 1);
    let record = &records[0].0;
    assert_eq!(record.session, "second");
    assert_eq!(record.agent, Agent::Codex);
    assert!(record.adapter);
    assert_eq!(record.pane, "w1:p2");
    assert_eq!(record.cwd, abs("/work"));

    // An id that could not be typed back drops the record rather than
    // leaving the older session to be continued.
    keeper.opened("not safe; rm -rf");
    assert!(restore::list(dir.path(), None).records.is_empty());

    keeper.opened("third");
    keeper.ended();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn only_a_plain_builtin_chat_in_a_listening_herdr_pane_is_kept() {
    let endpoint: EndpointId = ENDPOINT.parse().unwrap();
    let dir = Some(PathBuf::from("/state"));
    let cwd = Path::new("/work");
    let keep = |dir: Option<PathBuf>, target: Option<&Target>, endpoint, agent: &AgentChoice| {
        Keeper::new(dir, target, endpoint, agent, false, cwd).is_some()
    };
    assert!(keep(
        dir.clone(),
        Some(&target()),
        Some(&endpoint),
        &builtin(Vec::new())
    ));
    assert!(!keep(
        None,
        Some(&target()),
        Some(&endpoint),
        &builtin(Vec::new())
    ));
    assert!(!keep(
        dir.clone(),
        None,
        Some(&endpoint),
        &builtin(Vec::new())
    ));
    assert!(!keep(
        dir.clone(),
        Some(&target()),
        None,
        &builtin(Vec::new())
    ));
    assert!(!keep(
        dir.clone(),
        Some(&target()),
        Some(&endpoint),
        &builtin(vec!["--model".into()])
    ));
    let command = AgentChoice::Command {
        program: "my-agent".into(),
        args: Vec::new(),
    };
    assert!(!keep(dir, Some(&target()), Some(&endpoint), &command));
}

#[test]
fn a_switched_chat_restores_the_agent_it_switched_to() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint: EndpointId = ENDPOINT.parse().unwrap();
    let mut keeper = Keeper::new(
        Some(dir.path().to_owned()),
        Some(&target()),
        Some(&endpoint),
        &builtin(Vec::new()),
        false,
        &abs("/work"),
    )
    .unwrap();
    keeper.opened("codex-session");
    keeper.switched(Agent::Claude);
    // Until Claude's session opens, nothing restores the chat to Codex.
    assert!(restore::list(dir.path(), None).records.is_empty());
    keeper.opened("claude-session");
    let records = restore::list(dir.path(), None).records;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].0.agent, Agent::Claude);
    assert_eq!(records[0].0.session, "claude-session");
}

#[test]
fn shared_keeper_repersists_latest_state_until_ended() {
    #[derive(Clone, Default)]
    struct Spy(Arc<Mutex<Vec<String>>>);

    impl Continuity for Spy {
        fn agent_started(&self, pid: u32) -> anyhow::Result<()> {
            self.0.lock().unwrap().push(format!("started:{pid}"));
            Ok(())
        }
        fn switched(&mut self, agent: Agent) {
            self.0
                .lock()
                .unwrap()
                .push(format!("switched:{}", agent.name()));
        }
        fn agent_switched(&mut self, pid: u32) {
            self.0.lock().unwrap().push(format!("agent_switched:{pid}"));
        }
        fn hold_for_switch(&self) -> crate::Result<()> {
            Ok(())
        }
        fn opened(&self, session: &str) {
            self.0.lock().unwrap().push(format!("opened:{session}"));
        }
        fn ended(&self) {
            self.0.lock().unwrap().push("ended".to_owned());
        }
    }

    let spy = Spy::default();
    let events = Arc::clone(&spy.0);
    let shared = SharedKeeper::new(Box::new(spy), 101);
    shared.opened("sess-1");

    // A same-agent restart calls hold_for_switch without switched(): repersist
    // must not re-publish the old pid or session while the restart is held.
    shared.hold_for_switch().unwrap();
    events.lock().unwrap().clear();
    shared.repersist();
    assert!(events.lock().unwrap().is_empty());

    // Once the replacement pid starts, repersist writes only the new pid until
    // the replacement session opens.
    shared.agent_switched(202);
    events.lock().unwrap().clear();
    shared.repersist();
    assert_eq!(*events.lock().unwrap(), vec!["started:202"]);

    shared.opened("sess-2");
    events.lock().unwrap().clear();
    shared.repersist();
    assert_eq!(
        *events.lock().unwrap(),
        vec!["started:202", "opened:sess-2"]
    );

    // Switching agents also drops the prior session until the new one opens.
    shared.switched(Agent::Claude);
    shared.agent_switched(303);
    events.lock().unwrap().clear();
    shared.repersist();
    assert_eq!(*events.lock().unwrap(), vec!["started:303"]);

    // Once ended, a racing repersist must not resurrect the record.
    shared.ended();
    events.lock().unwrap().clear();
    shared.repersist();
    assert!(events.lock().unwrap().is_empty());
}
