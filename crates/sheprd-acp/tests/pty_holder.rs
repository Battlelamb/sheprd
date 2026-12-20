#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    fs,
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest as _, Sha256};
use sheprd_client::private_endpoint::{Closer, Connection, Reader, Writer};
use sheprd_daemon::{
    boot::BootId,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, PromptMark, ResumeReport, TerminalId,
        read_from_holder, read_hello, write_to_holder,
    },
    paths::DaemonPaths,
    protocol::ResumeCommand,
    scrollback::{REPLAY_RESET_SUFFIX, RingLog, sanitize_replay},
};

const BIN: &str = env!("CARGO_BIN_EXE_sheprd-acp");
const WAIT_LIMIT: Duration = Duration::from_secs(15);

struct HolderGuard {
    child: Child,
    socket_path: PathBuf,
}

impl HolderGuard {
    fn spawn(
        paths: &DaemonPaths,
        terminal_id: &TerminalId,
        boot_id: &BootId,
        cwd: &Path,
        cols: u16,
        rows: u16,
        argv: &[&str],
    ) -> Self {
        paths.ensure_layout().unwrap();
        let socket_path = paths.pty_socket_path(terminal_id).unwrap();
        let scrollback_dir = paths.scrollback_dir(terminal_id).unwrap();

        let mut cmd = sheprd_client::new_command(BIN);
        cmd.arg("pty-holder")
            .arg("--id")
            .arg(terminal_id.as_str())
            .arg("--socket")
            .arg(&socket_path)
            .arg("--scrollback-dir")
            .arg(&scrollback_dir)
            .arg("--boot-id")
            .arg(boot_id.as_str())
            .arg("--cwd")
            .arg(cwd)
            .arg("--cols")
            .arg(cols.to_string())
            .arg("--rows")
            .arg(rows.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !argv.is_empty() {
            cmd.arg("--").args(argv);
        }

        let mut child = cmd.spawn().unwrap();
        let deadline = Instant::now() + WAIT_LIMIT;
        while Instant::now() < deadline {
            if let Ok(conn) = Connection::connect(&socket_path, Duration::from_millis(50)) {
                drop(conn);
                return Self { child, socket_path };
            }
            if let Some(status) = child.try_wait().unwrap() {
                panic!("pty-holder exited early with {status}");
            }
            thread::sleep(Duration::from_millis(15));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!(
            "timed out waiting for pty-holder socket at {}",
            socket_path.display()
        );
    }

    fn wait_exit(&mut self) -> std::process::ExitStatus {
        let deadline = Instant::now() + WAIT_LIMIT;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        panic!("timed out waiting for pty-holder to exit cleanly");
    }
}

impl Drop for HolderGuard {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        sheprd_client::private_endpoint::release(&self.socket_path);
    }
}

struct TestClient {
    closer: Closer,
    hello: HolderHello,
    reader: BufReader<Reader>,
    writer: BufWriter<Writer>,
}

impl TestClient {
    fn connect(socket_path: &Path) -> Self {
        let conn = Connection::connect(socket_path, WAIT_LIMIT).unwrap();
        let (mut reader, writer, closer) = conn.split().unwrap();
        reader.set_timeout(Some(WAIT_LIMIT)).unwrap();
        let mut reader = BufReader::new(reader);
        let hello = read_hello(&mut reader)
            .unwrap()
            .expect("expected HolderHello");
        Self {
            closer,
            hello,
            reader,
            writer: BufWriter::new(writer),
        }
    }

    fn send(&mut self, msg: &DaemonToHolder) {
        write_to_holder(&mut self.writer, msg).unwrap();
    }

    fn read(&mut self) -> Option<HolderToDaemon> {
        read_from_holder(&mut self.reader).unwrap()
    }

    fn read_scrollback(&mut self, max_bytes: usize) -> Vec<u8> {
        self.send(&DaemonToHolder::ReadScrollback { max_bytes });
        let mut buf = Vec::new();
        let deadline = Instant::now() + WAIT_LIMIT;
        while Instant::now() < deadline {
            match self.read() {
                Some(HolderToDaemon::ScrollbackChunk { bytes, eof, .. }) => {
                    buf.extend_from_slice(&bytes);
                    if eof {
                        return buf;
                    }
                }
                Some(_) => {}
                None => panic!("EOF while reading scrollback"),
            }
        }
        panic!("timed out waiting for scrollback EOF");
    }

    fn close(self) {
        self.closer.close();
    }
}

// Input can echo before the shell prints its first prompt. Start the reply on
// a fresh line and wait for its terminator, even across multiple PTY frames.
const PRINT_TOKEN: &str = r#"printf '\nTOKEN=%s\n' "$OSC7577_TOKEN""#;

fn shell_token(output: &str) -> Option<&str> {
    output.split_inclusive('\n').find_map(|line| {
        let token = line.strip_suffix('\n')?.strip_prefix("TOKEN=")?.trim_end();
        (token.len() >= 22 && !token.contains('$')).then_some(token)
    })
}

#[test]
fn shell_token_waits_for_a_complete_line_after_the_prompt() {
    let partial = "# \r\nTOKEN=abcdefghijklmnopqrstuvwxyz";
    assert_eq!(shell_token(partial), None);
    assert_eq!(
        shell_token(&format!("{partial}\r\n")),
        Some("abcdefghijklmnopqrstuvwxyz")
    );
}

fn sign_osc7577(body: &str, token: &str) -> String {
    let digest = Sha256::digest(format!("{body}:{token}"));
    let mac = digest.iter().fold(String::new(), |mut out, byte| {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
        out
    });
    format!("\\033]7577;{body}:mac={mac}\\033\\\\")
}

#[test]
fn pty_holder_echo_resize_and_osc_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::from_root(tmp.path().join("state"));
    let cwd = tmp.path().join("work");
    fs::create_dir_all(&cwd).unwrap();
    let id = TerminalId::new("term-osc").unwrap();
    let boot = BootId::new("boot-osc-1").unwrap();

    let mut holder = HolderGuard::spawn(&paths, &id, &boot, &cwd, 80, 24, &["/bin/sh"]);
    let mut client = TestClient::connect(&holder.socket_path);
    assert_eq!(client.hello.terminal_id, id);
    assert_eq!(client.hello.boot_id, boot);
    assert_eq!(client.hello.cols, 80);
    assert_eq!(client.hello.rows, 24);
    assert!(client.hello.pid > 0);

    // Resize PTY and verify stty reports the new geometry + extract OSC7577_TOKEN
    // + prove the shell owns a real controlling TTY (`stty size </dev/tty`).
    client.send(&DaemonToHolder::Resize {
        cols: 103,
        rows: 31,
        pixel_w: 0,
        pixel_h: 0,
    });
    client.send(&DaemonToHolder::Input {
        // Job-control diagnostics can land between a separate label and stty's output.
        bytes: format!("{PRINT_TOKEN}; printf 'SIZE=%s\\n' \"$(stty size </dev/tty)\"\n")
            .into_bytes(),
    });

    let mut output_buf = Vec::new();
    let mut token = None;
    let mut saw_size = false;
    let deadline = Instant::now() + WAIT_LIMIT;
    while Instant::now() < deadline && (token.is_none() || !saw_size) {
        if let Some(HolderToDaemon::Output { bytes, .. }) = client.read() {
            output_buf.extend_from_slice(&bytes);
            let text = String::from_utf8_lossy(&output_buf);
            token = shell_token(&text).map(str::to_owned);
            if text.contains("SIZE=31 103") {
                saw_size = true;
            }
        }
    }
    let token = token.expect("shell should receive OSC7577_TOKEN");
    assert!(saw_size, "stty size did not reflect resize 31x103");

    // Emit OSC 2 title, OSC 7 cwd, OSC 133 prompt marks, a forged OSC 7577, and a valid OSC 7577.
    let argv_b64 = format!(
        "{},{}",
        STANDARD.encode("claude"),
        STANDARD.encode("--resume")
    );
    let cwd_b64 = STANDARD.encode("/tmp/resumed-dir");
    let forged_seq = sign_osc7577(
        &format!("pid=99:time=500:argv={argv_b64}:cwd={cwd_b64}"),
        "forged_token_0123456789abcdef",
    );
    let valid_seq = sign_osc7577(
        &format!("pid=99:time=501:argv={argv_b64}:cwd={cwd_b64}"),
        &token,
    );
    let script = format!(
        "printf '\\033]2;holder-title\\007\\033]7;file://localhost/tmp/osc7-dir\\033\\\\\\033]133;A\\007\\033]133;D;0\\007{forged_seq}{valid_seq}'; exit 0\n"
    );
    client.send(&DaemonToHolder::Input {
        bytes: script.into_bytes(),
    });

    let mut saw_title = false;
    let mut saw_cwd = false;
    let mut saw_prompt_start = false;
    let mut saw_prompt_done = false;
    let mut saw_resume = None;
    let mut saw_exit = None;

    let meta_deadline = Instant::now() + WAIT_LIMIT;
    while Instant::now() < meta_deadline && saw_exit.is_none() {
        match client.read() {
            Some(HolderToDaemon::Meta(meta)) => {
                if meta.title.as_deref() == Some("holder-title") {
                    saw_title = true;
                }
                if meta.cwd.as_deref() == Some("/tmp/osc7-dir") {
                    saw_cwd = true;
                }
                if meta.osc133 == Some(PromptMark::PromptStart) {
                    saw_prompt_start = true;
                }
                if meta.osc133 == Some(PromptMark::CommandFinished { exit_code: Some(0) }) {
                    saw_prompt_done = true;
                }
                if let Some(report) = meta.osc7577 {
                    saw_resume = Some(report);
                }
            }
            Some(HolderToDaemon::Exited { code, signal }) => {
                saw_exit = Some((code, signal));
            }
            Some(_) => {}
            None => break,
        }
    }

    assert!(saw_title, "expected OSC 2 title update");
    assert!(saw_cwd, "expected OSC 7 cwd update");
    assert!(saw_prompt_start, "expected OSC 133;A prompt start");
    assert!(saw_prompt_done, "expected OSC 133;D;0 command finished");
    assert_eq!(
        saw_resume,
        Some(ResumeReport::Set(ResumeCommand {
            argv: vec!["claude".to_owned(), "--resume".to_owned()],
            cwd: Some("/tmp/resumed-dir".to_owned()),
            pid: 99,
            time: 501,
        }))
    );
    assert_eq!(saw_exit, Some((Some(0), None)));

    let status = holder.wait_exit();
    assert!(status.success());
}

#[test]
fn pty_holder_survives_daemon_disconnect_and_preserves_state_and_scrollback() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::from_root(tmp.path().join("state"));
    let root_cwd = tmp.path().join("work");
    let sub_cwd = root_cwd.join("nested");
    fs::create_dir_all(&sub_cwd).unwrap();
    let sub_cwd_real = fs::canonicalize(&sub_cwd).unwrap();
    let id = TerminalId::new("term-survive").unwrap();
    let boot = BootId::new("boot-survive-1").unwrap();

    let mut holder = HolderGuard::spawn(&paths, &id, &boot, &root_cwd, 80, 24, &["/bin/sh"]);

    // 1. First client (simulating the original daemon) mutates shell state, sets title + OSC 7577, and prints output.
    let mut client1 = TestClient::connect(&holder.socket_path);
    let original_pid = client1.hello.pid;
    let setup_cmd = format!(
        "export SHEPRD_SURVIVE=alive_after_reconnect; cd '{}'; {PRINT_TOKEN}\n",
        sub_cwd_real.display()
    );
    client1.send(&DaemonToHolder::Input {
        bytes: setup_cmd.into_bytes(),
    });

    let mut seen = Vec::new();
    let mut token = None;
    let deadline = Instant::now() + WAIT_LIMIT;
    while Instant::now() < deadline && token.is_none() {
        if let Some(HolderToDaemon::Output { bytes, .. }) = client1.read() {
            seen.extend_from_slice(&bytes);
            token = shell_token(&String::from_utf8_lossy(&seen)).map(str::to_owned);
        }
    }
    let token = token.expect("shell should receive OSC7577_TOKEN");

    let argv_b64 = STANDARD.encode("my-resumed-app");
    let valid_resume = sign_osc7577(&format!("pid=77:time=900:argv={argv_b64}"), &token);
    let emit_cmd =
        format!("printf '\\033]2;survive-title\\007{valid_resume}BEFORE_DAEMON_KILL_MARKER\\n'\n");
    client1.send(&DaemonToHolder::Input {
        bytes: emit_cmd.into_bytes(),
    });

    let deadline = Instant::now() + WAIT_LIMIT;
    while Instant::now() < deadline {
        if let Some(HolderToDaemon::Output { bytes, .. }) = client1.read() {
            seen.extend_from_slice(&bytes);
            if String::from_utf8_lossy(&seen).contains("BEFORE_DAEMON_KILL_MARKER") {
                break;
            }
        }
    }
    assert!(String::from_utf8_lossy(&seen).contains("BEFORE_DAEMON_KILL_MARKER"));

    // Gracefully detach with `preserve_shell: true` AND drop client 1 completely.
    client1.send(&DaemonToHolder::Shutdown {
        preserve_shell: true,
    });
    client1.close();
    thread::sleep(Duration::from_millis(80));

    // 2. Brand-new client (simulating restarted/upgraded daemon) reconnects to same socket.
    let mut client2 = TestClient::connect(&holder.socket_path);
    assert_eq!(client2.hello.pid, original_pid);
    assert!(client2.hello.ring_seq > 0);

    // Reconnecting client must receive retained title + OSC 7577 resume metadata right after HolderHello.
    let retained = match client2.read() {
        Some(HolderToDaemon::Meta(meta)) => meta,
        other => panic!("expected retained Meta snapshot on reconnect, got {other:?}"),
    };
    assert_eq!(retained.title.as_deref(), Some("survive-title"));
    assert_eq!(
        retained.osc7577,
        Some(ResumeReport::Set(ResumeCommand {
            argv: vec!["my-resumed-app".to_owned()],
            cwd: None,
            pid: 77,
            time: 900,
        }))
    );

    // Request prior scrollback from disk ring-log.
    let scrollback = client2.read_scrollback(65536);
    assert!(
        String::from_utf8_lossy(&scrollback).contains("BEFORE_DAEMON_KILL_MARKER"),
        "expected prior output in scrollback, got: {}",
        String::from_utf8_lossy(&scrollback)
    );

    // Attach a simultaneous 3rd client to verify multi-client broadcast.
    let mut client3 = TestClient::connect(&holder.socket_path);
    assert_eq!(client3.hello.pid, original_pid);

    client2.send(&DaemonToHolder::Input {
        bytes: b"printf 'STATE=%s:%s\\n' \"$SHEPRD_SURVIVE\" \"$(pwd -P)\"\n".to_vec(),
    });

    let expected = format!("STATE=alive_after_reconnect:{}", sub_cwd_real.display());
    let mut buf2 = Vec::new();
    let mut buf3 = Vec::new();
    let verify_deadline = Instant::now() + WAIT_LIMIT;
    while Instant::now() < verify_deadline {
        if !String::from_utf8_lossy(&buf2).contains(&expected)
            && let Some(HolderToDaemon::Output { bytes, .. }) = client2.read()
        {
            buf2.extend_from_slice(&bytes);
        }
        if !String::from_utf8_lossy(&buf3).contains(&expected)
            && let Some(HolderToDaemon::Output { bytes, .. }) = client3.read()
        {
            buf3.extend_from_slice(&bytes);
        }
        if String::from_utf8_lossy(&buf2).contains(&expected)
            && String::from_utf8_lossy(&buf3).contains(&expected)
        {
            break;
        }
    }
    assert!(
        String::from_utf8_lossy(&buf2).contains(&expected),
        "client2 did not observe preserved shell state `{expected}`, got:\n{}",
        String::from_utf8_lossy(&buf2)
    );
    assert!(
        String::from_utf8_lossy(&buf3).contains(&expected),
        "client3 did not observe simultaneous broadcast `{expected}`"
    );

    // Verify duplicate pty-holder on an already-listening socket exits non-zero
    // without printing READY or disrupting the live holder.
    let dup = sheprd_client::new_command(BIN)
        .arg("pty-holder")
        .arg("--id")
        .arg(id.as_str())
        .arg("--socket")
        .arg(&holder.socket_path)
        .arg("--scrollback-dir")
        .arg(paths.scrollback_dir(&id).unwrap())
        .arg("--boot-id")
        .arg(boot.as_str())
        .arg("--cwd")
        .arg(&root_cwd)
        .arg("--announce-ready")
        .arg("--")
        .arg("/bin/sh")
        .output()
        .unwrap();
    assert!(
        !dup.status.success(),
        "duplicate pty-holder should fail when socket is already active"
    );
    assert!(
        dup.stdout.is_empty(),
        "failed duplicate holder must not announce READY: {:?}",
        String::from_utf8_lossy(&dup.stdout)
    );

    // Cleanly terminate holder with `preserve_shell: false`.
    client2.send(&DaemonToHolder::Shutdown {
        preserve_shell: false,
    });
    let _ = holder.wait_exit();
    client2.close();
    client3.close();
}

#[test]
fn simulated_reboot_revival_restores_sanitized_scrollback_cwd_and_command() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::from_root(tmp.path().join("state"));
    let saved_cwd = tmp.path().join("project-dir");
    fs::create_dir_all(&saved_cwd).unwrap();
    let saved_cwd_real = fs::canonicalize(&saved_cwd).unwrap();

    // --- Part A: Shell revival with sanitized scrollback + restore divider ---
    let shell_id = TerminalId::new("term-reboot-shell").unwrap();
    let old_boot = BootId::new("boot-old-001").unwrap();
    let new_boot = BootId::new("boot-new-002").unwrap();

    {
        let mut old_holder = HolderGuard::spawn(
            &paths,
            &shell_id,
            &old_boot,
            &saved_cwd_real,
            80,
            24,
            &["/bin/sh"],
        );
        let mut client = TestClient::connect(&old_holder.socket_path);
        client.send(&DaemonToHolder::Input {
            bytes: b"printf 'PRE_REBOOT_HISTORY\\033[?1049h\\033[c\\033[6n\\033]10;?\\007END_HISTORY\\n'\n"
                .to_vec(),
        });

        let mut seen = Vec::new();
        let deadline = Instant::now() + WAIT_LIMIT;
        while Instant::now() < deadline {
            if let Some(HolderToDaemon::Output { bytes, .. }) = client.read() {
                seen.extend_from_slice(&bytes);
                if String::from_utf8_lossy(&seen).contains("END_HISTORY") {
                    break;
                }
            }
        }
        assert!(String::from_utf8_lossy(&seen).contains("END_HISTORY"));

        // Simulate reboot: terminate old holder (flushes ring-log on shutdown).
        client.send(&DaemonToHolder::Shutdown {
            preserve_shell: false,
        });
        let _ = old_holder.wait_exit();
        client.close();
    }

    // Prepare sanitized pre-reboot scrollback + restore divider on disk before launching revived holder.
    let scrollback_dir = paths.scrollback_dir(&shell_id).unwrap();
    let raw_before = RingLog::open(&scrollback_dir).unwrap().read_all().unwrap();
    assert!(!raw_before.is_empty());
    let sanitized = sanitize_replay(&raw_before);
    let divider = format!(
        "\r\n\x1b[2m── restored after reboot · {} ──\x1b[0m\r\n",
        saved_cwd_real.display()
    );
    let _ = fs::remove_file(scrollback_dir.join("a.log"));
    let _ = fs::remove_file(scrollback_dir.join("b.log"));
    {
        let mut fresh = RingLog::open(&scrollback_dir).unwrap();
        fresh.append(&sanitized).unwrap();
        fresh.append(divider.as_bytes()).unwrap();
        fresh.flush().unwrap();
    }

    let mut revived_holder = HolderGuard::spawn(
        &paths,
        &shell_id,
        &new_boot,
        &saved_cwd_real,
        80,
        24,
        &["/bin/sh"],
    );
    let mut client = TestClient::connect(&revived_holder.socket_path);
    assert_eq!(client.hello.boot_id, new_boot);

    let replayed = client.read_scrollback(65536);
    let replayed_text = String::from_utf8_lossy(&replayed);
    assert!(replayed_text.contains("PRE_REBOOT_HISTORY"));
    assert!(replayed_text.contains("END_HISTORY"));
    assert!(
        replayed_text.contains(&format!(
            "── restored after reboot · {} ──",
            saved_cwd_real.display()
        )),
        "restore divider missing from replay:\n{replayed_text}"
    );
    // Device queries must be stripped, and reset trailer must be present.
    assert!(!replayed.windows(3).any(|w| w == b"\x1b[c"));
    assert!(!replayed.windows(4).any(|w| w == b"\x1b[6n"));
    assert!(!replayed.windows(7).any(|w| w == b"\x1b]10;?\x07"));
    assert!(
        replayed
            .windows(REPLAY_RESET_SUFFIX.len())
            .any(|w| w == REPLAY_RESET_SUFFIX)
    );

    // Verify revived shell is running in the exact saved cwd.
    client.send(&DaemonToHolder::Input {
        bytes: b"printf 'REVIVED_CWD=%s\\n' \"$(pwd -P)\"; exit 0\n".to_vec(),
    });
    let expected_cwd = format!("REVIVED_CWD={}", saved_cwd_real.display());
    let mut out = Vec::new();
    let deadline = Instant::now() + WAIT_LIMIT;
    while Instant::now() < deadline {
        match client.read() {
            Some(HolderToDaemon::Output { bytes, .. }) => {
                out.extend_from_slice(&bytes);
                if String::from_utf8_lossy(&out).contains(&expected_cwd) {
                    break;
                }
            }
            Some(HolderToDaemon::Exited { .. }) | None => break,
            Some(_) => {}
        }
    }
    assert!(
        String::from_utf8_lossy(&out).contains(&expected_cwd),
        "expected `{expected_cwd}`, got:\n{}",
        String::from_utf8_lossy(&out)
    );
    let _ = revived_holder.wait_exit();
    client.close();

    // --- Part B: OSC 7577 / AutoRestart revived command launch in saved cwd ---
    let cmd_id = TerminalId::new("term-reboot-cmd").unwrap();
    let mut cmd_holder = HolderGuard::spawn(
        &paths,
        &cmd_id,
        &new_boot,
        &saved_cwd_real,
        80,
        24,
        &[
            "/bin/sh",
            "-c",
            "printf 'RESUMED_CMD_AT=%s\\n' \"$(pwd -P)\"; sleep 5",
        ],
    );
    let mut cmd_client = TestClient::connect(&cmd_holder.socket_path);
    let expected_cmd = format!("RESUMED_CMD_AT={}", saved_cwd_real.display());
    // The command may have already printed before client connected — check both scrollback and live stream!
    let mut combined = cmd_client.read_scrollback(65536);
    let cmd_deadline = Instant::now() + WAIT_LIMIT;
    while Instant::now() < cmd_deadline
        && !String::from_utf8_lossy(&combined).contains(&expected_cmd)
    {
        if let Some(HolderToDaemon::Output { bytes, .. }) = cmd_client.read() {
            combined.extend_from_slice(&bytes);
        }
    }
    assert!(
        String::from_utf8_lossy(&combined).contains(&expected_cmd),
        "expected `{expected_cmd}`, got:\n{}",
        String::from_utf8_lossy(&combined)
    );
    cmd_client.send(&DaemonToHolder::Shutdown {
        preserve_shell: false,
    });
    let _ = cmd_holder.wait_exit();
    cmd_client.close();
}

#[test]
fn large_paste_into_non_reading_process_does_not_block_control_shutdown() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::from_root(tmp.path().join("state"));
    let cwd = tmp.path().to_path_buf();
    let id = TerminalId::new("term-paste").unwrap();
    let boot = BootId::new("boot-paste-1").unwrap();

    // Start a foreground process that never reads stdin so the kernel TTY input
    // buffer fills quickly during a large paste.
    let mut holder = HolderGuard::spawn(
        &paths,
        &id,
        &boot,
        &cwd,
        80,
        24,
        &["/bin/sh", "-c", "sleep 30"],
    );
    let mut client = TestClient::connect(&holder.socket_path);

    // Send 300 chunks of 4 KiB (~1.2 MiB, exceeding kernel TTY input buffer and old 256-frame cap).
    let payload = vec![b'A'; 4096];
    for _ in 0..300 {
        client.send(&DaemonToHolder::Input {
            bytes: payload.clone(),
        });
    }

    // Immediately follow with Shutdown on the SAME client connection: control
    // frames must reach the coordinator promptly without wedging on the paste.
    client.send(&DaemonToHolder::Shutdown {
        preserve_shell: false,
    });
    let status = holder.wait_exit();
    assert!(
        status.success(),
        "pty-holder should exit cleanly on Shutdown, got {status}"
    );
    client.close();
}

#[test]
fn revived_holder_resets_stale_pre_reboot_modes_before_banner() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::from_root(tmp.path().join("state"));
    let cwd = tmp.path().to_path_buf();
    let id = TerminalId::new("term-revive-modes").unwrap();
    let boot = BootId::new("boot-revive-modes").unwrap();

    // Seed pre-reboot scrollback left inside alternate screen + mouse tracking + bracketed paste.
    let scrollback_dir = paths.scrollback_dir(&id).unwrap();
    let mut ring = RingLog::open(&scrollback_dir).unwrap();
    ring.append(b"\x1b[?1049h\x1b[?1000h\x1b[?2004hfullscreen app")
        .unwrap();
    ring.flush().unwrap();
    drop(ring);

    // Launch pty-holder directly (as daemon reboot recovery does) with --restore-banner.
    let socket_path = paths.pty_socket_path(&id).unwrap();
    let mut cmd = sheprd_client::new_command(env!("CARGO_BIN_EXE_sheprd-acp"));
    cmd.args([
        "pty-holder",
        "--id",
        id.as_str(),
        "--socket",
        socket_path.to_str().unwrap(),
        "--scrollback-dir",
        scrollback_dir.to_str().unwrap(),
        "--boot-id",
        boot.as_str(),
        "--cwd",
        cwd.to_str().unwrap(),
        "--cols",
        "80",
        "--rows",
        "24",
        "--announce-ready",
        "--restore-banner",
        "restored after reboot",
        "--",
        "/bin/sh",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    let mut child = cmd.spawn().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut stdout_reader = BufReader::new(stdout);
    let mut ready_line = String::new();
    std::io::BufRead::read_line(&mut stdout_reader, &mut ready_line).unwrap();
    assert!(
        ready_line.starts_with("READY "),
        "unexpected ready line: {ready_line:?}"
    );

    let mut client = TestClient::connect(&socket_path);
    let replay = client.read_scrollback(256 * 1024);
    let reset_pos = replay
        .windows(REPLAY_RESET_SUFFIX.len())
        .position(|w| w == REPLAY_RESET_SUFFIX)
        .expect("revived holder scrollback must contain REPLAY_RESET_SUFFIX");
    let banner_pos = replay
        .windows(b"restored after reboot".len())
        .position(|w| w == b"restored after reboot")
        .expect("revived holder scrollback must contain restore banner");
    assert!(
        reset_pos < banner_pos,
        "REPLAY_RESET_SUFFIX must precede the restore banner"
    );

    client.send(&DaemonToHolder::Shutdown {
        preserve_shell: false,
    });
    let status = child.wait().unwrap();
    assert!(status.success());
    client.close();
}
