use super::*;
use crate::control_dir::ControlDir;
use std::{
    fs, io,
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    process::{Command, Stdio},
};

const WAIT: Duration = Duration::from_secs(10);

/// A test's files: the fake `ssh`, its dial log, and the masters' pid files.
/// Removed when the test ends.
struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn starts(&self) -> usize {
        fs::read_to_string(self.dir.join("log")).map_or(0, |log| log.lines().count())
    }

    /// The pid of the master behind `socket`.
    fn pid(&self, socket: &Path) -> String {
        let name = socket.parent().unwrap().file_name().unwrap();
        let mut file = name.to_owned();
        file.push(".pid");
        fs::read_to_string(self.dir.join(file))
            .unwrap()
            .trim()
            .to_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A stand-in for `ssh` that logs each master dial, then runs `then` with
/// `$socket` set to the control socket path it was given and `$pid` to where
/// it records its pid (outside the socket directory, which the watchdog
/// removes). `-G` exits 255 by default so the registry falls back to literal
/// target keys; use [`fake_with_resolve`] to test `ssh -G` identity resolution.
fn fake(name: &str, then: &str) -> (Arc<Registry>, Fixture) {
    fake_with(name, "exit 255", "exit 255", then, IDLE)
}

/// [`fake`] that answers `ssh -O check` with `check`, `ssh -G` with `resolve`,
/// and stops idle masters after `idle`.
fn fake_with(
    name: &str,
    check: &str,
    resolve: &str,
    then: &str,
    idle: Duration,
) -> (Arc<Registry>, Fixture) {
    let dir = std::env::temp_dir().join(format!("herdr-mux-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let program = dir.join("ssh");
    crate::test_executable::write(
        &program,
        format!(
            "#!/bin/sh\n\
resolve_config() {{\n\
{resolve}\n\
}}\n\
for arg; do\n\
    if [ \"$arg\" = -G ]; then\n\
        resolve_config \"$@\"\n\
        exit $?\n\
    fi\n\
done\n\
case $1 in -O) {check};; esac\n\
echo start >> '{fixture}/log'\n\
for arg; do case $arg in ControlPath=*) socket=${{arg#ControlPath=}};; esac; done\n\
pid=\"{fixture}/$(basename \"$(dirname \"$socket\")\").pid\"\n\
{then}\n",
            fixture = dir.display()
        ),
        0o700,
    )
    .unwrap();
    (Registry::new(program, idle), Fixture { dir })
}

const READY: &str = r#"echo $$ > "$pid"; : > "$socket"; exec sleep 30"#;

fn open(registry: &Arc<Registry>, lane: Lane) -> Open {
    registry.open("devbox", lane, Instant::now() + WAIT, || false)
}

fn open_shared(registry: &Arc<Registry>, lane: Lane) -> Channel {
    match open(registry, lane) {
        Open::Shared(channel) => channel,
        other => panic!("expected shared channel, got {other:?}"),
    }
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        thread::sleep(POLL);
    }
}

#[test]
fn concurrent_commands_share_one_dial() {
    let (registry, fixture) = fake("concurrent", READY);
    let channels: Vec<Channel> = thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| scope.spawn(|| open_shared(&registry, Lane::Quick)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    assert_eq!(fixture.starts(), 1);
    assert!(channels.iter().all(|c| c.socket == channels[0].socket));
}

#[test]
fn all_lanes_on_one_target_share_one_master_and_control_path() {
    let (registry, fixture) = fake("all-lanes", READY);
    let quick = open_shared(&registry, Lane::Quick);
    let bulk = open_shared(&registry, Lane::Bulk);
    let stream = open_shared(&registry, Lane::Stream);
    let OpenForward::Shared(forward) =
        registry.open_forward("devbox", Instant::now() + WAIT, || false)
    else {
        panic!("expected shared forward lease");
    };
    assert_eq!(fixture.starts(), 1);
    assert_eq!(quick.socket, bulk.socket);
    assert_eq!(quick.socket, stream.socket);
    assert_eq!(quick.socket, forward.socket);
}

#[test]
fn resolved_identities_reuse_one_master_and_isolate_different_targets_or_identities() {
    // Fake `ssh -G` resolves `m4` and `penso@m4` to the same host/user/key,
    // `bob@m4` to a different account, and `m4-altkey` to a different key.
    let resolve = r#"
target=
for arg; do target=$arg; done
case "$target" in
    m4|penso@m4)
        printf 'user penso\nhostname m4-pro-4.taile9ca9.ts.net\nport 22\nidentityfile ~/.ssh/id_ed25519_sk\nidentitiesonly yes\n'
        exit 0;;
    bob@m4)
        printf 'user bob\nhostname m4-pro-4.taile9ca9.ts.net\nport 22\nidentityfile ~/.ssh/id_ed25519_sk\nidentitiesonly yes\n'
        exit 0;;
    m4-altkey)
        printf 'user penso\nhostname m4-pro-4.taile9ca9.ts.net\nport 22\nidentityfile ~/.ssh/id_other_sk\nidentitiesonly yes\n'
        exit 0;;
    *)
        exit 255;;
esac
"#;
    let (registry, fixture) = fake_with("identities", "exit 255", resolve, READY, IDLE);

    let Open::Shared(first) = registry.open_with_keys(
        "m4",
        HostKeys::Verify,
        Lane::Quick,
        Instant::now() + WAIT,
        || false,
    ) else {
        panic!("expected shared channel for m4");
    };
    let Open::Shared(same_alias) = registry.open_with_keys(
        "penso@m4",
        HostKeys::Verify,
        Lane::Stream,
        Instant::now() + WAIT,
        || false,
    ) else {
        panic!("expected shared channel for penso@m4");
    };
    assert_eq!(first.socket, same_alias.socket);
    assert_eq!(fixture.starts(), 1);

    // Different account on the same host gets its own master and ControlPath.
    let Open::Shared(other_user) = registry.open_with_keys(
        "bob@m4",
        HostKeys::Verify,
        Lane::Quick,
        Instant::now() + WAIT,
        || false,
    ) else {
        panic!("expected shared channel for bob@m4");
    };
    assert_ne!(first.socket, other_user.socket);
    assert_eq!(fixture.starts(), 2);

    // Same host & account with a different key gets its own master and ControlPath.
    let Open::Shared(other_key) = registry.open_with_keys(
        "m4-altkey",
        HostKeys::Verify,
        Lane::Quick,
        Instant::now() + WAIT,
        || false,
    ) else {
        panic!("expected shared channel for m4-altkey");
    };
    assert_ne!(first.socket, other_key.socket);
    assert_ne!(other_user.socket, other_key.socket);
    assert_eq!(fixture.starts(), 3);

    // Different host-key policy on the same host stays isolated.
    let Open::Shared(unverified) = registry.open_with_keys(
        "m4",
        HostKeys::Skip,
        Lane::Quick,
        Instant::now() + WAIT,
        || false,
    ) else {
        panic!("expected shared channel for unverified m4");
    };
    assert_ne!(first.socket, unverified.socket);
    assert_eq!(fixture.starts(), 4);
}

#[test]
fn a_users_own_master_is_remembered_for_the_host() {
    let (registry, fixture) = fake_with("remembered-master", "exit 0", "exit 255", READY, IDLE);
    assert!(matches!(open(&registry, Lane::Stream), Open::UserMaster));
    assert!(registry.rides_user_master("devbox", Lane::Stream));
    // The user's master closes: it is forgotten, not counted on.
    let check = fixture.dir.join("ssh");
    let script = fs::read_to_string(&check)
        .unwrap()
        .replace("-O) exit 0;;", "-O) exit 255;;");
    crate::test_executable::write(&check, script, 0o700).unwrap();
    assert!(!registry.rides_user_master("devbox", Lane::Stream));
    assert!(!registry.rides_user_master("devbox", Lane::Stream));
    // No master of this process's was started for it.
    assert_eq!(fixture.starts(), 0);
    let (registry, _fixture) = fake("own-master", READY);
    assert!(matches!(open(&registry, Lane::Stream), Open::Shared(_)));
    assert!(!registry.rides_user_master("devbox", Lane::Stream));
}

#[test]
fn a_full_master_waits_for_a_freed_channel_instead_of_opening_a_second_login() {
    let (registry, fixture) = fake("full-wait", READY);
    let mut held: Vec<Channel> = (0..MAX_CHANNELS)
        .map(|_| open_shared(&registry, Lane::Quick))
        .collect();
    let socket = held[0].socket.clone();
    // With all channels busy and a short deadline, times out without starting a second master.
    assert!(matches!(
        registry.open(
            "devbox",
            Lane::Quick,
            Instant::now() + Duration::from_millis(80),
            || false
        ),
        Open::Timeout
    ));
    assert_eq!(fixture.starts(), 1);
    // A waiting command reuses the same master as soon as one slot frees up.
    let waiter = thread::spawn({
        let registry = registry.clone();
        move || open_shared(&registry, Lane::Bulk)
    });
    thread::sleep(Duration::from_millis(60));
    held.pop();
    let reused = waiter.join().unwrap();
    assert_eq!(reused.socket, socket);
    assert_eq!(fixture.starts(), 1);
}

#[test]
fn stream_channels_leave_headroom_for_quick_and_bulk_commands() {
    let (registry, fixture) = fake("stream-cap", READY);
    let streams: Vec<Channel> = (0..MAX_STREAM_CHANNELS)
        .map(|_| open_shared(&registry, Lane::Stream))
        .collect();
    assert_eq!(fixture.starts(), 1);
    // Stream channels are capped below MAX_CHANNELS without starting a second master.
    assert!(matches!(
        registry.open(
            "devbox",
            Lane::Stream,
            Instant::now() + Duration::from_millis(100),
            || false,
        ),
        Open::Timeout
    ));
    assert_eq!(fixture.starts(), 1);
    // Quick and Bulk commands still get the reserved channels on the same master.
    let quick: Vec<Channel> = (0..(MAX_CHANNELS - MAX_STREAM_CHANNELS))
        .map(|_| open_shared(&registry, Lane::Quick))
        .collect();
    assert_eq!(fixture.starts(), 1);
    assert_eq!(quick[0].socket, streams[0].socket);
}

#[test]
fn a_master_that_fails_to_start_backs_off_without_direct_login_fallback() {
    let (registry, fixture) = fake(
        "failing",
        "printf 'Permission denied (publickey).\\n' >&2; exit 255",
    );
    assert!(matches!(
        open(&registry, Lane::Quick),
        Open::Refused(SshFailure::Auth)
    ));
    // During backoff, subsequent commands see the classified refusal without re-dialing.
    assert!(matches!(
        open(&registry, Lane::Quick),
        Open::Refused(SshFailure::Auth)
    ));
    assert_eq!(fixture.starts(), 1);
    // Explicit probe clearance retries immediately.
    registry.clear_failure("devbox", HostKeys::Verify);
    assert!(matches!(
        open(&registry, Lane::Quick),
        Open::Refused(SshFailure::Auth)
    ));
    assert_eq!(fixture.starts(), 2);
}

#[test]
fn unsupported_master_options_fall_back_to_direct_connection() {
    let (registry, fixture) = fake(
        "unsupported",
        "printf 'command-line line 0: Bad configuration option: forkafterauthentication\\n' >&2; exit 255",
    );
    assert!(matches!(open(&registry, Lane::Quick), Open::Direct));
    assert!(matches!(open(&registry, Lane::Quick), Open::Direct));
    assert_eq!(fixture.starts(), 1);
}

#[test]
fn a_waiting_command_stops_at_its_deadline_while_the_master_finishes_starting() {
    let (registry, fixture) = fake(
        "slow",
        &format!(r#"while [ ! -f "${{pid%/*}}/ready" ]; do sleep 0.01; done; {READY}"#),
    );
    // Pre-populate the identity cache so the short deadline exercises the
    // master-startup wait deterministically even under heavy test load.
    let _ = registry.resolve_key("devbox", HostKeys::Verify, Instant::now() + WAIT, || false);
    let (finished, result) = std::sync::mpsc::sync_channel(1);
    let waiting = thread::spawn({
        let registry = registry.clone();
        move || {
            let early = registry.open(
                "devbox",
                Lane::Quick,
                Instant::now() + Duration::from_millis(100),
                || false,
            );
            finished.send(early).unwrap();
        }
    });
    wait_until(|| fixture.starts() == 1);
    // Caller's deadline ends the wait with Timeout (not Direct), while the
    // master it started still comes up for subsequent commands.
    assert!(matches!(result.recv_timeout(WAIT).unwrap(), Open::Timeout));
    waiting.join().unwrap();
    fs::write(fixture.dir.join("ready"), "").unwrap();
    assert!(matches!(open(&registry, Lane::Quick), Open::Shared(_)));
    assert_eq!(fixture.starts(), 1);
}

#[test]
fn a_cancelled_command_stops_waiting() {
    let (registry, _fixture) = fake("cancelled", &format!("sleep 1; {READY}"));
    let started = Instant::now();
    assert!(matches!(
        registry.open("devbox", Lane::Quick, Instant::now() + WAIT, || true),
        Open::Cancelled
    ));
    assert!(started.elapsed() < Duration::from_millis(900));
}

#[test]
fn a_master_that_ended_is_replaced() {
    let (registry, fixture) = fake("ended", r#"echo $$ > "$pid"; : > "$socket"; sleep 0.3"#);
    let first = open_shared(&registry, Lane::Quick);
    let (socket, pid) = (first.socket.clone(), fixture.pid(&first.socket));
    drop(first);
    wait_until(|| !alive(&pid));
    wait_until(|| {
        let mut hosts = registry.lock();
        sweep(&mut hosts, Instant::now(), IDLE);
        hosts.values().all(|host| host.masters.is_empty())
    });
    let second = open_shared(&registry, Lane::Quick);
    assert_ne!(second.socket, socket);
    assert_eq!(fixture.starts(), 2);
}

#[test]
fn a_stale_or_missing_control_socket_evicts_and_replaces_the_master() {
    let (registry, fixture) = fake("stale-socket", READY);
    let first = open_shared(&registry, Lane::Quick);
    let first_socket = first.socket.clone();
    let first_pid = fixture.pid(&first_socket);
    drop(first);
    // Remove the control socket while the master process still runs.
    fs::remove_file(&first_socket).unwrap();
    let second = open_shared(&registry, Lane::Quick);
    assert_ne!(second.socket, first_socket);
    assert_eq!(fixture.starts(), 2);
    wait_until(|| !alive(&first_pid));

    // Stale vs live Unix socket classification.
    assert!(socket_connect_alive(Ok(())));
    assert!(!socket_connect_alive(Err(
        io::ErrorKind::ConnectionRefused.into()
    )));
    assert!(!socket_connect_alive(Err(io::ErrorKind::NotFound.into())));
    assert!(socket_connect_alive(Err(
        io::ErrorKind::PermissionDenied.into()
    )));

    // When the environment allows connecting to local Unix sockets, verify
    // live vs dropped listeners end to end.
    let dir = ControlDir::create("herdr-mux-stale-sock").unwrap();
    let sock = dir.socket();
    let listener = UnixListener::bind(&sock).unwrap();
    if !matches!(
        UnixStream::connect(&sock),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied
    ) {
        assert!(socket_alive(&sock));
        drop(listener);
        // macOS has no SOCK_CLOEXEC, so std marks the listener close-on-exec
        // only after socket(). A fake master that another test spawns in that
        // window inherits the listener and keeps it accepting until it exits;
        // wait for that copy to close rather than asserting at once.
        wait_until(|| !socket_alive(&sock));
    }
}

#[test]
fn a_retired_master_finishes_its_commands_then_stops() {
    let (registry, fixture) = fake("retired", READY);
    let old = open_shared(&registry, Lane::Quick);
    let old_pid = fixture.pid(&old.socket);
    registry.retire("devbox");
    let new = open_shared(&registry, Lane::Quick);
    assert_ne!(new.socket, old.socket);
    assert_eq!(fixture.starts(), 2);
    // The retired master still serves the command on it.
    assert!(alive(&old_pid));
    let old_dir = old.socket.parent().unwrap().to_owned();
    drop(old);
    wait_until(|| !alive(&old_pid));
    wait_until(|| !old_dir.exists());
    assert!(alive(&fixture.pid(&new.socket)));
}

#[test]
fn an_idle_master_is_stopped() {
    let idle = Duration::from_millis(500);
    let (registry, fixture) = fake_with("idle", "exit 255", "exit 255", READY, idle);
    let channel = open_shared(&registry, Lane::Quick);
    let pid = fixture.pid(&channel.socket);
    drop(channel);
    let dropped = Instant::now();
    wait_until(|| !alive(&pid));
    assert!(dropped.elapsed() >= idle);
    assert!(registry.lock().is_empty());
    wait_until(|| !registry.janitor.load(Ordering::Acquire));
}

#[test]
fn a_used_master_is_not_stopped_while_busy_or_soon_after() {
    let idle = Duration::from_millis(500);
    let (registry, fixture) = fake_with("busy", "exit 255", "exit 255", READY, idle);
    let channel = open_shared(&registry, Lane::Quick);
    let pid = fixture.pid(&channel.socket);
    thread::sleep(idle * 2);
    assert!(alive(&pid));
    drop(channel);
    thread::sleep(idle / 2);
    assert!(alive(&pid));
    wait_until(|| !alive(&pid));
}

#[test]
fn a_master_still_starting_when_the_host_is_retired_is_not_used() {
    let (registry, fixture) = fake("retired-starting", &format!("sleep 0.5; {READY}"));
    let waiting = thread::spawn({
        let registry = registry.clone();
        move || open_shared(&registry, Lane::Quick)
    });
    wait_until(|| fixture.starts() == 1);
    registry.retire("devbox");
    let channel = waiting.join().unwrap();
    assert_eq!(fixture.starts(), 2);
    let key = Key::Literal {
        target: "devbox".to_owned(),
        host_keys: HostKeys::Verify,
    };
    let hosts = registry.lock();
    let masters = &hosts[&key].masters;
    assert_eq!(masters.len(), 1);
    assert_eq!(masters[0].socket, channel.socket);
}

#[test]
fn the_master_ends_when_this_process_goes_away() {
    let (registry, fixture) = fake("orphan", READY);
    let mut master = launch(&registry.program, "devbox", HostKeys::Verify, true, 1).unwrap();
    let pid = fixture.pid(&master.socket);
    let mut shell = master.process.child.take().unwrap();
    shell.kill().unwrap();
    shell.wait().unwrap();
    assert!(alive(&pid));
    drop(master.process.stdin.take());
    wait_until(|| !alive(&pid));
}

#[test]
fn masters_are_private_foreground_children_and_channels_reuse_control_path() {
    let socket = Path::new("/tmp/herdr-mux-1-1/c");
    let master = master_args("me@box", HostKeys::Verify, socket);
    let has = |args: &[String], option: &str| args.iter().any(|arg| arg == option);
    for option in [
        "ControlMaster=yes",
        "ControlPersist=no",
        "ForkAfterAuthentication=no",
        "StrictHostKeyChecking=yes",
        "BatchMode=yes",
        "ControlPath=/tmp/herdr-mux-1-1/c",
    ] {
        assert!(has(&master, option), "{option}");
    }
    assert!(!has(&master, "Compression=yes"));
    assert_eq!(master[..2], ["-N", "-T"]);
    assert_eq!(master[master.len() - 2..], ["--", "me@box"]);
    assert!(!has(&master, "ControlPath=none"));

    let channel = channel_command("me@box", HostKeys::Verify, "true", socket);
    let args: Vec<_> = channel
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    // OpenSSH keeps the first value: the private socket, then never a master.
    assert_eq!(args[..2], ["-o", "ControlPath=/tmp/herdr-mux-1-1/c"]);
    assert!(has(&args, "ControlMaster=no"));
    assert!(has(&args, "StrictHostKeyChecking=yes"));
    assert!(!has(&args, "ControlPath=none"));
    assert_eq!(args[args.len() - 3..], ["--", "me@box", "true"]);
}

#[test]
#[ignore = "requires HERDR_MUX_TEST_SSH, a host reachable with noninteractive SSH"]
fn commands_on_a_real_host_share_one_master() {
    let target = std::env::var("HERDR_MUX_TEST_SSH").unwrap();
    let registry = Registry::new("ssh", IDLE);
    let outputs: Vec<String> = thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| {
                scope.spawn(|| {
                    let Open::Shared(channel) =
                        registry.open(&target, Lane::Quick, Instant::now() + WAIT, || false)
                    else {
                        panic!("expected shared channel");
                    };
                    let output =
                        channel_command(&target, HostKeys::Verify, "echo $PPID", &channel.socket)
                            .stdin(Stdio::null())
                            .stderr(Stdio::null())
                            .output()
                            .unwrap();
                    assert!(output.status.success());
                    String::from_utf8(output.stdout).unwrap()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(outputs.len(), 6);
    assert_eq!(registry.lock().len(), 1);
    eprintln!("Shared channels ran: {outputs:?}");
}

#[test]
fn only_a_reconnecting_bridge_retires_the_masters() {
    let (registry, fixture) = fake("bridge", READY);
    let first = open_shared(&registry, Lane::Quick);
    // The first connect of a bridge keeps the master a startup read opened.
    assert!(!registry.bridge_connecting("devbox", "default"));
    assert!(!registry.bridge_connecting("devbox", "work"));
    assert_eq!(open_shared(&registry, Lane::Quick).socket, first.socket);
    // A reconnect may take another network path.
    assert!(registry.bridge_connecting("devbox", "default"));
    assert_ne!(open_shared(&registry, Lane::Quick).socket, first.socket);
    assert_eq!(fixture.starts(), 2);
}

#[test]
fn a_master_that_ignores_sigterm_is_still_ended() {
    let (registry, fixture) = fake("ignores-term", &format!("trap '' TERM; {READY}"));
    let channel = open_shared(&registry, Lane::Quick);
    let pid = fixture.pid(&channel.socket);
    drop(channel);
    sweep(&mut registry.lock(), Instant::now() + IDLE, IDLE);
    wait_until(|| !alive(&pid));
}

#[test]
fn a_watchdog_that_inherits_ignored_sigterm_leaves_no_watcher_behind() {
    let dir = ControlDir::create("herdr-mux-test").unwrap();
    let mut watchdog = Command::new("/bin/sh")
        .args([
            "-c",
            r#"trap '' TERM; exec /bin/sh -c "$0" herdr-ssh-mux "$@""#,
            WATCHDOG,
        ])
        .arg(dir.path())
        .args(["/bin/sh", "-c", "sleep 0.2; exit 3"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = watchdog.stdin.take().unwrap();
    assert_eq!(watchdog.wait().unwrap().code(), Some(3));
    let written = io::Write::write_all(&mut stdin, b"x");
    assert_eq!(
        written.map_err(|error| error.kind()),
        Err(io::ErrorKind::BrokenPipe)
    );
}

#[test]
fn a_host_with_the_users_own_master_gets_none_of_ours() {
    let (registry, fixture) = fake_with("user-master", "exit 0", "exit 255", READY, IDLE);
    assert!(matches!(open(&registry, Lane::Quick), Open::UserMaster));
    assert_eq!(fixture.starts(), 0);
}

#[test]
fn repeated_failures_back_off_longer_up_to_a_ceiling() {
    assert_eq!(backoff(1), BACKOFF);
    assert_eq!(backoff(2), BACKOFF * 2);
    assert_eq!(backoff(3), BACKOFF * 4);
    assert_eq!(backoff(40), MAX_BACKOFF);
    let (registry, _fixture) = fake("backoff", "exit 255");
    let key = Key::Literal {
        target: "devbox".to_owned(),
        host_keys: HostKeys::Verify,
    };
    for failures in 1..=3 {
        let asked = Instant::now();
        assert!(matches!(open(&registry, Lane::Quick), Open::Refused(_)));
        let mut hosts = registry.lock();
        let host = hosts.get_mut(&key).unwrap();
        assert_eq!(host.failures, failures);
        let Phase::Failed { until, .. } = host.phase else {
            panic!("not backing off");
        };
        assert!(until >= asked + backoff(failures));
        // Let the next open try again at once.
        host.phase = Phase::Failed {
            until: Instant::now(),
            failure: None,
        };
    }
}

#[test]
fn a_master_for_a_skipped_host_reads_no_known_hosts_ahead_of_the_default() {
    let socket = Path::new("/tmp/herdr-mux-1-1/c");
    let args = master_args("skipped-master.test", HostKeys::Skip, socket);
    let at = |option: &str| args.iter().position(|arg| arg == option);
    let strict = at("StrictHostKeyChecking=yes").unwrap();
    for option in [
        "StrictHostKeyChecking=no",
        "UserKnownHostsFile=/dev/null",
        "GlobalKnownHostsFile=/dev/null",
    ] {
        assert!(at(option).is_some_and(|at| at < strict), "{option}");
    }
    let verified = master_args("verified-master.test", HostKeys::Verify, socket);
    assert!(
        !verified
            .iter()
            .any(|arg| arg == "UserKnownHostsFile=/dev/null")
    );
}

#[test]
fn reconnects_and_new_host_keys_advance_the_generation() {
    let target = "generation-test-host";
    let before = super::super::generation(target);
    super::super::host_keys_changed(target);
    assert_eq!(super::super::generation(target), before + 1);
    assert_eq!(super::super::generation("generation-other-host"), 0);
}

#[test]
fn relay_lanes_share_one_master() {
    let relay = "penso@r-0123456789abcdef.sheprd.invalid";
    let (registry, fixture) = fake("relay-shared", READY);
    let Open::Shared(quick) = registry.open(relay, Lane::Quick, Instant::now() + WAIT, || false)
    else {
        panic!("expected shared quick channel");
    };
    let Open::Shared(bulk) = registry.open(relay, Lane::Bulk, Instant::now() + WAIT, || false)
    else {
        panic!("expected shared bulk channel");
    };
    let Open::Shared(stream) = registry.open(relay, Lane::Stream, Instant::now() + WAIT, || false)
    else {
        panic!("expected shared stream channel");
    };
    assert_eq!(fixture.starts(), 1);
    assert_eq!(quick.socket, bulk.socket);
    assert_eq!(quick.socket, stream.socket);
}

#[test]
fn bridge_connected_clears_master_start_backoff() {
    let relay = "penso@r-0123456789abcdef.sheprd.invalid";
    let (registry, fixture) = fake("bridge-connected", "exit 255");
    assert!(matches!(
        registry.open(relay, Lane::Stream, Instant::now() + WAIT, || false),
        Open::Refused(_)
    ));
    assert_eq!(fixture.starts(), 1);
    assert!(matches!(
        registry.open(relay, Lane::Stream, Instant::now() + WAIT, || false),
        Open::Refused(_)
    ));
    assert_eq!(fixture.starts(), 1);
    registry.bridge_connected(relay);
    assert!(matches!(
        registry.open(relay, Lane::Stream, Instant::now() + WAIT, || false),
        Open::Refused(_)
    ));
    assert_eq!(fixture.starts(), 2);
}

#[test]
fn relay_master_backoff_starts_short_and_grows_to_minutes() {
    assert_eq!(relay_backoff(1), RELAY_BACKOFF);
    assert_eq!(relay_backoff(2), RELAY_BACKOFF * 2);
    assert_eq!(relay_backoff(10), Duration::from_secs(5 * 60));
    assert_eq!(relay_backoff(u32::MAX), MAX_RELAY_BACKOFF);
    assert!(MAX_RELAY_BACKOFF < MAX_BACKOFF);
}

#[test]
fn an_automatic_reconnect_keeps_a_relay_host_s_backoff() {
    let refused = |registry: &Arc<Registry>, target: &str| {
        assert!(matches!(
            registry.open(target, Lane::Stream, Instant::now() + WAIT, || false),
            Open::Refused(_)
        ));
    };
    let relay = "penso@r-0123456789abcdef.sheprd.invalid";
    let (registry, fixture) = fake("relay-reconnect", "exit 255");
    for _ in 0..3 {
        registry.bridge_connecting(relay, "default");
        refused(&registry, relay);
    }
    assert_eq!(fixture.starts(), 1, "retries wait out the backoff");
    registry.forget_failures(relay);
    registry.bridge_connecting(relay, "default");
    refused(&registry, relay);
    assert_eq!(fixture.starts(), 2, "a fresh start dials at once");

    let (registry, fixture) = fake("direct-reconnect", "exit 255");
    for _ in 0..2 {
        registry.bridge_connecting("devbox", "default");
        refused(&registry, "devbox");
    }
    assert_eq!(fixture.starts(), 2, "a direct host is tried every time");
}

#[test]
fn relay_master_launch_skips_user_master_check() {
    let relay = "penso@r-0123456789abcdef.sheprd.invalid";
    let (registry, fixture) = fake_with("relay-skip-check", "exit 0", "exit 255", READY, IDLE);
    let Open::Shared(channel) = registry.open(relay, Lane::Quick, Instant::now() + WAIT, || false)
    else {
        panic!("expected shared channel");
    };
    assert_eq!(fixture.starts(), 1);
    drop(channel);
}

#[test]
fn forward_leases_share_the_master_without_consuming_session_channels() {
    let idle = Duration::from_millis(500);
    let (registry, fixture) = fake_with("forward-lease", "exit 255", "exit 255", READY, idle);
    let channels: Vec<Channel> = (0..MAX_CHANNELS)
        .map(|_| open_shared(&registry, Lane::Quick))
        .collect();
    let OpenForward::Shared(lease) =
        registry.open_forward("devbox", Instant::now() + WAIT, || false)
    else {
        panic!("expected shared forward lease");
    };
    assert_eq!(fixture.starts(), 1);
    assert_eq!(lease.socket, channels[0].socket);
    assert!(lease.master_alive());
    let pid = fixture.pid(&lease.socket);
    drop(channels);
    thread::sleep(idle * 2);
    assert!(alive(&pid));
    assert!(lease.master_alive());
    drop(lease);
    wait_until(|| !alive(&pid));
}

#[test]
fn tailscale_banner_on_master_start_is_reported_immediately() {
    let (registry, fixture) = fake(
        "tailscale-banner",
        r#"printf '%s\n' \
'Tailscale SSH requires an additional check to connect to alice@node1:' \
'    https://login.tailscale.com/a/abc123' >&2
sleep 30"#,
    );
    let started = Instant::now();
    match open(&registry, Lane::Quick) {
        Open::Refused(SshFailure::Tailscale(check)) => {
            assert_eq!(check.url(), Some("https://login.tailscale.com/a/abc123"));
        }
        other => panic!("expected Tailscale refusal, got {other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(fixture.starts(), 1);
}

#[test]
fn master_launch_skips_user_master_check_when_config_has_no_control_path() {
    let resolve = "printf 'user penso\\nhostname fast.example\\nport 22\\n'; exit 0";
    // Even though `-O check` would return 0, `ssh -G` reported no ControlPath,
    // so `launch` skips spawning `ssh -O check` and starts our master directly.
    let (registry, fixture) = fake_with("skip-check", "exit 0", resolve, READY, IDLE);
    let channel = open_shared(&registry, Lane::Quick);
    assert_eq!(fixture.starts(), 1);
    drop(channel);
}

mod sign_ins;
