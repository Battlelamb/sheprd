use super::*;

#[test]
fn an_early_startup_return_reaps_only_the_agent_it_created() {
    let dir = tempfile::tempdir().unwrap();
    let spawned = spawn(
        &OsString::from("/bin/sh"),
        &["-c".into(), "exec sleep 30".into()],
        &[],
        dir.path(),
    )
    .unwrap();
    let owner = spawned.process.owned();
    assert!(matches!(*spawned.process.lock(), Leader::Owned(_)));
    drop(owner);
    assert!(matches!(*spawned.process.lock(), Leader::Reaped(_)));
}

#[test]
fn a_blocking_wait_leaves_stop_free_to_reap_the_same_child() {
    let dir = tempfile::tempdir().unwrap();
    let spawned = spawn(
        &"/bin/sh".into(),
        &["-c".into(), "exec sleep 5".into()],
        &[],
        dir.path(),
    )
    .unwrap();
    let watcher = spawned.process.clone();
    let waiter = thread::spawn(move || watcher.wait().unwrap());
    thread::sleep(Duration::from_millis(30));
    spawned.process.stop();
    let status = waiter.join().unwrap();
    assert!(!status.success());
    assert_eq!(spawned.process.wait().unwrap(), status);
}

#[test]
fn waiting_collects_the_natural_exit_status() {
    let dir = tempfile::tempdir().unwrap();
    let spawned = spawn(
        &"/bin/sh".into(),
        &["-c".into(), "exit 17".into()],
        &[],
        dir.path(),
    )
    .unwrap();
    assert_eq!(spawned.process.wait().unwrap().code(), Some(17));
    // Even the first stop (e.g. dropping the startup guard much later)
    // must decline to signal this now reusable PID.
    assert!(matches!(*spawned.process.lock(), Leader::Reaped(_)));
    drop(spawned.process.owned());
    assert_eq!(spawned.process.wait().unwrap().code(), Some(17));
}
