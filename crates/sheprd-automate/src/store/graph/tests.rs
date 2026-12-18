use super::*;

fn task(name: &str, after: &[&str]) -> Task {
    Task {
        name: name.into(),
        path: format!("/{name}.luau"),
        hash: "abc".into(),
        after: after.iter().map(|s| s.to_string()).collect(),
    }
}

fn prepare(tasks: &[Task]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("state.sqlite")).unwrap();
    for t in tasks {
        store.approve(&t.path, &t.hash, "test", 1).unwrap()
    }
    store.submit_graph("example", tasks).unwrap();
    assert!(matches!(
        store.submit_graph("example", tasks),
        Err(Error::DuplicateGraph(_))
    ));
    (dir, store)
}

fn claim(store: &Store, ready: &Ready) -> Option<i64> {
    store
        .claim_task(
            ready,
            &NewRun {
                path: ready.path.clone(),
                name: ready.name.clone(),
                trigger: 0,
                trigger_name: None,
                reason: Reason::Manual,
                scheduled: None,
                hash: ready.hash.clone(),
                started_at: 2,
                input: None,
            },
        )
        .unwrap()
}

#[test]
fn fan_in_requires_every_receipt_and_survives_restart() {
    let (dir, store) = prepare(&[task("c", &["b", "a"]), task("a", &[]), task("b", &[])]);
    let ready = store.ready_tasks().unwrap();
    assert_eq!(ready.len(), 2);
    for t in &ready {
        let run = claim(&store, t).unwrap();
        assert_eq!(claim(&store, t), None);
        assert_eq!(store.handoff(run).unwrap().as_deref(), Some(""));
        store
            .record_answer(run, &format!("{}\n{{date}}", t.name))
            .unwrap();
        store.settle_tasks().unwrap();
        assert!(store.ready_tasks().unwrap().iter().all(|r| r.name != "c"));
        store.finish_run(run, RunState::Completed, None, 3).unwrap();
        store.settle_tasks().unwrap();
    }
    drop(store);
    let reopened = Store::open(&dir.path().join("state.sqlite")).unwrap();
    let ready = reopened.ready_tasks().unwrap();
    assert_eq!(ready.len(), 1);
    let run = claim(&reopened, &ready[0]).unwrap();
    let text = reopened.handoff(run).unwrap().unwrap();
    assert!(text.ends_with("[\"a\",\"a\\n{date}\"]\n[\"b\",\"b\\n{date}\"]\n"));
    assert_eq!(reopened.runs(None, 10).unwrap().len(), 3);
    reopened.interrupt_running(4).unwrap();
    reopened.settle_tasks().unwrap();
    assert!(reopened.ready_tasks().unwrap().is_empty());
    assert_eq!(
        reopened.graph_status("example").unwrap()[2].state,
        "interrupted"
    );
}

#[test]
fn missing_receipt_failure_or_stop_blocks_descendants_only() {
    for state in [
        RunState::Completed,
        RunState::Failed,
        RunState::Stopped,
        RunState::Halted,
        RunState::Interrupted,
    ] {
        let (_dir, store) = prepare(&[
            task("a", &[]),
            task("b", &["a"]),
            task("c", &["b"]),
            task("d", &[]),
        ]);
        let run = claim(&store, &store.ready_tasks().unwrap()[0]).unwrap();
        if state != RunState::Completed {
            store.record_answer(run, "ignored").unwrap();
        }
        store.finish_run(run, state, None, 3).unwrap();
        store.settle_tasks().unwrap();
        let tasks = store.graph_status("example").unwrap();
        assert_eq!(tasks[1].state, "blocked");
        assert_eq!(tasks[2].state, "blocked");
        assert_eq!(tasks[3].state, "ready");
    }
}

#[test]
fn stale_claims_cannot_outrun_approval_pause_or_cancel() {
    let (_dir, store) = prepare(&[task("a", &[])]);
    let ready = store.ready_tasks().unwrap().remove(0);
    store.approve(&ready.path, "changed", "test", 2).unwrap();
    assert_eq!(
        store.graph_status("example").unwrap()[0].state,
        "approval-required"
    );
    assert_eq!(claim(&store, &ready), None);
    store.approve(&ready.path, "abc", "test", 3).unwrap();
    store
        .set_switch(
            &ready.path,
            &Switch {
                paused: true,
                ..Switch::default()
            },
        )
        .unwrap();
    assert_eq!(claim(&store, &ready), None);
    assert_eq!(store.graph_status("example").unwrap()[0].state, "paused");
    store.set_switch(&ready.path, &Switch::default()).unwrap();
    store.cancel_graph("example").unwrap();
    assert_eq!(claim(&store, &ready), None);
    assert!(store.runs(None, 10).unwrap().is_empty());
}

#[test]
fn cancellation_releases_stored_answers_and_preserves_active_runs() {
    let (_dir, store) = prepare(&[task("a", &[]), task("b", &["a"]), task("c", &[])]);
    let ready = store.ready_tasks().unwrap();
    let first = claim(&store, &ready[0]).unwrap();
    let active = claim(&store, &ready[1]).unwrap();
    assert!(store.record_answer(first, &"x".repeat(4097)).is_err());
    store.record_answer(first, "answer").unwrap();
    store
        .finish_run(first, RunState::Completed, None, 3)
        .unwrap();
    store.settle_tasks().unwrap();
    store.cancel_graph("example").unwrap();
    let states = store.graph_status("example").unwrap();
    assert_eq!(states[0].state, "done");
    assert_eq!(states[1].state, "cancelled");
    assert_eq!(states[2].run, Some(active));
    assert_eq!(states[2].state, "running");
    let count: i64 = store
        .connection
        .query_row("SELECT count(answer) FROM graph_tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}
