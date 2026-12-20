use super::*;

#[test]
fn only_folders_that_look_like_profiles_are_listed_newest_first() {
    let home = tempfile::tempdir().unwrap();
    let older = Profile::new(home.path().join("1-1"));
    older.create().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let newer = Profile::new(home.path().join("2-2"));
    newer.create().unwrap();
    // A folder without `projects` is not a profile, and is never touched.
    std::fs::create_dir_all(home.path().join("other")).unwrap();
    std::fs::write(home.path().join("note.txt"), "x").unwrap();
    assert_eq!(profiles(home.path()), [newer, older]);
}

#[test]
fn a_profile_no_app_answers_for_is_not_running_and_cannot_be_quit() {
    let home = tempfile::tempdir().unwrap();
    let profile = Profile::new(home.path().join("1-1"));
    profile.create().unwrap();
    assert!(!profile.running());
    assert!(matches!(profile.quit(), Err(Error::Quit(_))));
    assert_eq!(profile.journal_entries(), 0);
    std::fs::write(profile.journal(), "{}\n{}\n").unwrap();
    assert_eq!(profile.journal_entries(), 2);
}

#[test]
fn the_profile_selects_herdr_core_and_nothing_else() {
    let home = tempfile::tempdir().unwrap();
    let profile = Profile::new(home.path().join("1-1"));
    profile.create().unwrap();
    let config = std::fs::read_to_string(
        profile
            .root()
            .join("config")
            .join(sheprd_client::local_path::CONFIG_DIR_NAME)
            .join("config-gpui.toml"),
    )
    .unwrap();
    assert_eq!(config.trim(), "terminal_backend = \"herdr-core\"");
}

#[cfg(unix)]
#[test]
fn a_home_too_long_for_sockets_moves_to_a_private_tmp_folder() {
    use std::os::unix::fs::PermissionsExt;
    let short = PathBuf::from("/s");
    assert_eq!(profile::home_in(short.clone()).unwrap(), short);
    let moved = profile::home_in(PathBuf::from(format!("/{}", "x".repeat(80)))).unwrap();
    assert!(
        moved.to_string_lossy().starts_with("/tmp/sheprd-demo-"),
        "{}",
        moved.display()
    );
    let mode = std::fs::metadata(&moved).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[cfg(unix)]
#[test]
fn launch_refuses_an_already_running_explicit_profile() {
    let dir = tempfile::Builder::new()
        .prefix("sd-")
        .tempdir_in("/tmp")
        .unwrap();
    let home = dir.path().join("h");
    std::fs::create_dir_all(&home).unwrap();
    let profile = Profile::new(home.join("p"));
    profile.create().unwrap();
    std::fs::write(profile.root().join("preset"), "solo").unwrap();
    let state_dir = profile.root().join("state").join("sheprd").join("app");
    std::fs::create_dir_all(&state_dir).unwrap();
    let sock_path = sheprd_control_protocol::socket::address(&state_dir).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(&sock_path).unwrap();
    assert!(profile.running());

    let result = launch_with(
        &home,
        &sheprd_demo::LaunchOptions::default(),
        None,
        Some(PathBuf::from("p")),
    );
    assert!(
        matches!(result, Err(Error::AlreadyRunning(ref root)) if root == profile.root()),
        "expected AlreadyRunning error, got {result:?}"
    );
    // The running profile's saved preset must not be overwritten.
    assert_eq!(
        std::fs::read_to_string(profile.root().join("preset")).unwrap(),
        "solo"
    );
}

#[cfg(unix)]
#[test]
fn wait_until_stopped_waits_for_delayed_shutdown() {
    let dir = tempfile::Builder::new()
        .prefix("sd-")
        .tempdir_in("/tmp")
        .unwrap();
    let profile = Profile::new(dir.path().join("p"));
    profile.create().unwrap();
    let state_dir = profile.root().join("state").join("sheprd").join("app");
    std::fs::create_dir_all(&state_dir).unwrap();
    let sock_path = sheprd_control_protocol::socket::address(&state_dir).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&sock_path).unwrap();
    assert!(profile.running());

    // Times out while the listener stays bound.
    assert!(!profile.wait_until_stopped(std::time::Duration::from_millis(60)));
    assert!(profile.running());

    // Returns true once the listener closes after a brief shutdown delay.
    let handle = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        drop(listener);
    });
    assert!(profile.wait_until_stopped(std::time::Duration::from_secs(2)));
    assert!(!profile.running());
    handle.join().unwrap();
}
