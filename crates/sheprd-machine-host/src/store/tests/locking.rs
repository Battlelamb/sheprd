use super::*;
use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

#[test]
fn update_in_waits_for_external_flock_on_machine_json_lock() {
    let root = tempfile::tempdir().unwrap();
    let folder = installed(root.path(), "work");
    let lock_path = folder.join(SETTINGS_LOCK_FILE);

    let external_lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    external_lock.lock().unwrap();

    let entered = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicBool::new(false));
    let entered_worker = Arc::clone(&entered);
    let completed_worker = Arc::clone(&completed);
    let folder_worker = folder.clone();

    let worker = thread::spawn(move || {
        update_in(&folder_worker, |settings| {
            entered_worker.store(true, Ordering::Release);
            Ok(Settings {
                cpus: 8,
                ..settings
            })
        })
        .unwrap();
        completed_worker.store(true, Ordering::Release);
    });

    // While the external advisory flock is held, `update_in` must block before
    // entering the read-modify-write callback.
    thread::sleep(Duration::from_millis(80));
    assert!(
        !entered.load(Ordering::Acquire),
        "update_in entered critical section while external flock was held"
    );
    assert!(!completed.load(Ordering::Acquire));

    drop(external_lock);
    worker.join().unwrap();

    assert!(entered.load(Ordering::Acquire));
    assert!(completed.load(Ordering::Acquire));
    let saved: Settings = read_json(&folder.join(SETTINGS)).unwrap();
    assert_eq!(saved.cpus, 8);
}

#[test]
fn concurrent_disjoint_updates_preserve_all_fields() {
    let root = tempfile::tempdir().unwrap();
    let folder = installed(root.path(), "work");
    let barrier = Arc::new(Barrier::new(2));

    let f1 = folder.clone();
    let b1 = Arc::clone(&barrier);
    let t1 = thread::spawn(move || {
        b1.wait();
        update_in(&f1, |settings| {
            thread::sleep(Duration::from_millis(20));
            Ok(Settings {
                cpus: 6,
                ..settings
            })
        })
        .unwrap();
    });

    let f2 = folder.clone();
    let b2 = Arc::clone(&barrier);
    let t2 = thread::spawn(move || {
        b2.wait();
        update_in(&f2, |settings| {
            thread::sleep(Duration::from_millis(20));
            Ok(Settings {
                memory_gib: 16,
                ..settings
            })
        })
        .unwrap();
    });

    t1.join().unwrap();
    t2.join().unwrap();

    let saved: Settings = read_json(&folder.join(SETTINGS)).unwrap();
    assert_eq!(saved.cpus, 6);
    assert_eq!(saved.memory_gib, 16);
}
