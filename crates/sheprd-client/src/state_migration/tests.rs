#![allow(clippy::unwrap_used)]

use super::*;
use std::{
    fs,
    io::{Read as _, Write as _},
    os::unix::{
        fs::symlink,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
};

fn old_state() -> (tempfile::TempDir, PathBuf, PathBuf) {
    // Short: socket paths are limited to about 100 bytes.
    let root = tempfile::Builder::new()
        .prefix("ssm")
        .tempdir_in("/tmp")
        .unwrap();
    let (legacy, current) = (APP.legacy(root.path()), APP.current(root.path()));
    fs::create_dir_all(legacy.join("traces")).unwrap();
    fs::write(legacy.join("traces/traces.sqlite3"), "sessions").unwrap();
    (root, legacy, current)
}

#[test]
fn state_moves_once_and_the_old_path_still_leads_to_it() {
    let (root, legacy, current) = old_state();
    assert!(migrate(root.path(), APP).unwrap());
    assert!(fs::symlink_metadata(&current).unwrap().is_dir());
    assert_eq!(fs::read_link(&legacy).unwrap(), current);
    assert_eq!(APP.resolve(root.path()), current);
    // An older build still writes to the old path.
    fs::write(legacy.join("late"), "kept").unwrap();
    assert_eq!(fs::read_to_string(current.join("late")).unwrap(), "kept");
    assert_eq!(
        fs::read_to_string(current.join("traces/traces.sqlite3")).unwrap(),
        "sessions"
    );
    assert!(!migrate(root.path(), APP).unwrap());
    assert!(fs::symlink_metadata(&current).unwrap().is_dir());
}

#[test]
fn a_running_program_keeps_its_files_and_sockets() {
    let (root, legacy, current) = old_state();
    let mut log = fs::File::create(legacy.join("log")).unwrap();
    let listener = UnixListener::bind(legacy.join("s")).unwrap();
    assert!(migrate(root.path(), APP).unwrap());
    log.write_all(b"after").unwrap();
    assert_eq!(fs::read_to_string(current.join("log")).unwrap(), "after");
    for path in [legacy.join("s"), current.join("s")] {
        let mut client = UnixStream::connect(path).unwrap();
        listener.accept().unwrap().0.write_all(b"ok").unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, "ok");
    }
}

#[test]
fn programs_starting_together_move_it_once() {
    let (root, legacy, current) = old_state();
    let moved = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| migrate(root.path(), APP).unwrap()))
            .collect();
        runs.into_iter()
            .map(|run| run.join().unwrap())
            .filter(|moved| *moved)
            .count()
    });
    assert_eq!(moved, 1);
    assert!(fs::symlink_metadata(&current).unwrap().is_dir());
    assert!(fs::symlink_metadata(&legacy).unwrap().is_symlink());
}

#[test]
fn a_move_cut_short_is_finished() {
    let (root, legacy, current) = old_state();
    fs::create_dir_all(current.parent().unwrap()).unwrap();
    symlink(&current, &current).unwrap();
    assert_eq!(APP.resolve(root.path()), legacy);
    assert!(migrate(root.path(), APP).unwrap());
    assert!(current.join("traces/traces.sqlite3").is_file());
}

#[test]
fn nothing_in_the_new_place_is_replaced() {
    let (root, legacy, current) = old_state();
    fs::create_dir_all(&current).unwrap();
    fs::write(current.join("mine"), "").unwrap();
    assert!(!migrate(root.path(), APP).unwrap());
    assert!(current.join("mine").is_file());
    assert!(legacy.join("traces/traces.sqlite3").is_file());
}

#[test]
fn a_folder_the_user_linked_elsewhere_stays_linked() {
    let (root, legacy, current) = old_state();
    let disk = root.path().join("disk");
    fs::rename(&legacy, &disk).unwrap();
    symlink(&disk, &legacy).unwrap();
    assert!(!migrate(root.path(), APP).unwrap());
    assert!(fs::symlink_metadata(&current).is_err());
    assert_eq!(APP.resolve(root.path()), legacy);
}

#[test]
fn the_luau_windows_folder_does_not_stop_the_chats() {
    let (root, _, _) = old_state();
    fs::create_dir_all(root.path().join("sheprd/acp")).unwrap();
    fs::create_dir_all(CHATS.legacy(root.path()).join("threads")).unwrap();
    assert!(migrate(root.path(), CHATS).unwrap());
    assert!(root.path().join("sheprd/chats/threads").is_dir());
    assert!(root.path().join("herdr/acp/threads").is_dir());
}
