//! Headless tests for per-`Host` `SheprdHub` routing, strict lazy connection
//! policy on remote SSH/WSL/cloud hosts, and graceful error handling when a
//! remote `sheprd-acp` predates `multiplex` v3.

use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use gpui::TestAppContext;
use sheprd_backend::{Spawn, TerminalId};
use sheprd_chat_protocol::{ClientKind, EndpointId, mux::Error as MuxError};
use sheprd_client::ConnectTarget;
use sheprd_daemon::{
    client::{ByteStream, DaemonClient, SheprdBackend, StreamOpener},
    protocol::{ClientFrame, REVISION, ServerFrame, VERSION, Welcome, read_frame, write_frame},
};

use crate::{
    browser::{Scope, TabId},
    config::TerminalBackend,
    core_terminals::{
        Error, Host, Purpose,
        sheprd_hub::{map_remote_mux_error, remote_multiplex_v3_script},
        target_supports_sheprd,
    },
    sidebar::layout_tests::fixture_window,
};

struct PipeBuf {
    data: VecDeque<u8>,
    closed: bool,
}

#[derive(Clone)]
struct PipeEnd {
    state: Arc<(Mutex<PipeBuf>, Condvar)>,
}

fn pipe() -> (PipeEnd, PipeEnd) {
    let state = Arc::new((
        Mutex::new(PipeBuf {
            data: VecDeque::new(),
            closed: false,
        }),
        Condvar::new(),
    ));
    (
        PipeEnd {
            state: Arc::clone(&state),
        },
        PipeEnd { state },
    )
}

impl PipeEnd {
    fn close(&self) {
        let (lock, cv) = &*self.state;
        lock.lock().unwrap().closed = true;
        cv.notify_all();
    }
}

impl Read for PipeEnd {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        while guard.data.is_empty() && !guard.closed {
            guard = cv.wait(guard).unwrap();
        }
        let n = buf.len().min(guard.data.len());
        for (slot, byte) in buf.iter_mut().zip(guard.data.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}

impl Write for PipeEnd {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        if guard.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        guard.data.extend(buf);
        cv.notify_all();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct StubOpener;

impl StreamOpener for StubOpener {
    fn open_terminal(&self, _id: &TerminalId) -> sheprd_daemon::Result<ByteStream> {
        Err(sheprd_daemon::Error::Disconnected)
    }

    fn open_chat(&self, _id: &EndpointId) -> sheprd_daemon::Result<ByteStream> {
        Err(sheprd_daemon::Error::Disconnected)
    }
}

/// Builds a connected in-memory [`SheprdBackend`] without touching sockets or
/// spawning external processes, so tests run identically on Linux, macOS, and Windows.
fn fake_sheprd_backend(boot_id: &str) -> SheprdBackend {
    let (c_to_s_r, c_to_s_w) = pipe();
    let (s_to_c_r, mut s_to_c_w) = pipe();
    let closer_r = s_to_c_r.clone();
    let closer_w = c_to_s_w.clone();
    let boot = boot_id.to_owned();

    thread::spawn(move || {
        let mut reader = c_to_s_r;
        if let Ok(Some(ClientFrame::Hello(_))) = read_frame(&mut reader) {
            let welcome = ServerFrame::Welcome(Welcome {
                version: VERSION,
                revision: REVISION,
                daemon_version: "0.1.0".into(),
                boot_id: sheprd_daemon::boot::BootId::new(boot).unwrap(),
                seq: 0,
            });
            let _ = write_frame(&mut s_to_c_w, &welcome);
            let _ = s_to_c_w.flush();
            // Stay connected until the client closes its write side.
            let mut sink = [0u8; 64];
            while matches!(reader.read(&mut sink), Ok(n) if n > 0) {}
        }
        s_to_c_w.close();
    });

    let stream = ByteStream {
        reader: Box::new(s_to_c_r),
        writer: Box::new(c_to_s_w),
        closer: Arc::new(move || {
            closer_r.close();
            closer_w.close();
        }),
    };
    let client = DaemonClient::connect_stream(stream, Arc::new(StubOpener), ClientKind::Gui)
        .expect("in-memory Welcome handshake must succeed");
    SheprdBackend::new(client, 1_000)
}

#[test]
fn remote_multiplex_v3_script_and_target_support() {
    let script = remote_multiplex_v3_script();
    assert!(script.contains("SHEPRD_CHAT_MUX_VERSION=3"));
    assert!(script.contains("multiplex"));
    assert!(script.contains("$HOME/.herdr/bin/sheprd-acp"));

    assert!(target_supports_sheprd(&ConnectTarget::Ssh {
        target: "devbox".into(),
        session: "default".into(),
    }));
    assert!(target_supports_sheprd(&ConnectTarget::Wsl {
        distro: "Ubuntu".into(),
        session: "default".into(),
    }));
    #[cfg(feature = "cloud")]
    assert!(target_supports_sheprd(&ConnectTarget::Cloud {
        provider: sheprd_client::CloudProvider::Container,
        account: "local".into(),
        id: "box-1".into(),
        machine: "box-1".into(),
        session: "default".into(),
    }));
    assert!(!target_supports_sheprd(&ConnectTarget::Local));
    assert!(!target_supports_sheprd(&ConnectTarget::Session {
        name: "work".into(),
        development: false,
    }));
    assert!(!target_supports_sheprd(&ConnectTarget::Socket(
        std::path::PathBuf::from("/tmp/other.sock")
    )));
    assert!(!target_supports_sheprd(&ConnectTarget::Demo {
        host: "demo".into(),
    }));
}

#[test]
fn map_remote_mux_error_produces_clear_version_diagnostics() {
    let old_v2 = map_remote_mux_error(sheprd_daemon::Error::Mux(MuxError::Version(2)));
    assert!(matches!(
        old_v2,
        Error::SheprdUnsupportedMultiplex { version: 2 }
    ));
    let message = old_v2.to_string();
    assert!(message.contains("multiplex v2"), "{message}");
    assert!(message.contains("v3 required"), "{message}");

    let missing = map_remote_mux_error(sheprd_daemon::Error::Mux(MuxError::NotMultiplexer));
    assert!(matches!(missing, Error::SheprdRemoteUnavailable));
    let message = missing.to_string();
    assert!(message.contains("multiplex v3"), "{message}");

    let banner = map_remote_mux_error(sheprd_daemon::Error::Mux(MuxError::UnknownKind(b'W')));
    assert!(matches!(banner, Error::SheprdRemoteUnavailable));
}

#[gpui::test]
fn sheprd_hub_routes_local_and_remote_hosts_independently(cx: &mut TestAppContext) {
    let scope = Scope::endpoint("ssh:devbox");
    let remote_host = Host::Remote(scope.clone());
    let target = ConnectTarget::Ssh {
        target: "devbox".into(),
        session: "default".into(),
    };

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:devbox".into(),
            "Devbox".into(),
            target.clone(),
            true,
        ));
        view
    });

    view.update_in(cx, |view, _, _| {
        assert!(view.core_terminals.sheprd_hub_idle());
        assert!(!view.core_terminals.sheprd_connected(&Host::Local));
        assert!(!view.core_terminals.sheprd_connected(&remote_host));

        let local_backend = fake_sheprd_backend("boot-local");
        let remote_backend = fake_sheprd_backend("boot-remote");
        view.core_terminals
            .sheprd_hub
            .insert_ready_for_test(Host::Local, None, local_backend);
        view.core_terminals.sheprd_hub.insert_ready_for_test(
            remote_host.clone(),
            Some(target.clone()),
            remote_backend,
        );

        assert_eq!(
            view.core_terminals
                .sheprd_backend_of(&Host::Local)
                .map(|b| b.client().welcome().boot_id.as_str()),
            Some("boot-local")
        );
        assert_eq!(
            view.core_terminals
                .sheprd_backend_of(&remote_host)
                .map(|b| b.client().welcome().boot_id.as_str()),
            Some("boot-remote")
        );
        assert!(view.core_terminals.hosts().contains(&remote_host));

        // Forgetting the remote host clears only its backend and leaves Local intact.
        view.core_terminals.forget_host(&remote_host);
        assert!(!view.core_terminals.sheprd_connected(&remote_host));
        assert!(view.core_terminals.sheprd_hub_idle_on(&remote_host));
        assert!(view.core_terminals.sheprd_connected(&Host::Local));
    });
}

#[gpui::test]
fn remote_sheprd_stays_lazy_until_selected_wanted_or_open_tab(cx: &mut TestAppContext) {
    let scope_a = Scope::endpoint("ssh:box-a");
    let scope_b = Scope::endpoint("ssh:box-b");
    let host_a = Host::Remote(scope_a.clone());
    let host_b = Host::Remote(scope_b.clone());
    let target_a = ConnectTarget::Ssh {
        target: "box-a".into(),
        session: "default".into(),
    };
    let target_b = ConnectTarget::Ssh {
        target: "box-b".into(),
        session: "default".into(),
    };

    let dialed = Arc::new(Mutex::new(Vec::<Host>::new()));
    let dialed_cb = Arc::clone(&dialed);

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:box-a".into(),
            "Box A".into(),
            target_a.clone(),
            true,
        ));
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:box-b".into(),
            "Box B".into(),
            target_b.clone(),
            true,
        ));
        view.core_terminals
            .sheprd_hub
            .set_connector_for_test(move |host, _, _| {
                dialed_cb.lock().unwrap().push(host.clone());
                Ok(fake_sheprd_backend(&format!("boot-{}", host.endpoint())))
            });
        view
    });

    // Helper to poll until the background connector finishes.
    let wait_poll = |view: &gpui::Entity<crate::SheprdWindow>,
                     cx: &mut gpui::VisualTestContext,
                     host: &Host| {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let ready = view.update_in(cx, |view, window, cx| {
                view.poll_core_hubs(window, cx);
                view.core_terminals.sheprd_connected(host)
            });
            if ready {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    };

    // Default backend (Core): polling must not connect local or any remote Sheprd daemon.
    view.update_in(cx, |view, window, cx| {
        view.config.terminal_backend = TerminalBackend::Core;
        view.poll_core_hubs(window, cx);
        assert!(view.core_terminals.sheprd_hub_idle());
    });
    assert!(dialed.lock().unwrap().is_empty());

    // Selecting Sheprd while Local is active connects ONLY Local; remote hosts remain idle.
    view.update_in(cx, |view, _, _| {
        view.config.terminal_backend = TerminalBackend::Sheprd;
        view.selected_endpoint = 0;
    });
    assert!(wait_poll(&view, cx, &Host::Local));
    view.update_in(cx, |view, _, _| {
        assert!(view.core_terminals.sheprd_hub_idle_on(&host_a));
        assert!(view.core_terminals.sheprd_hub_idle_on(&host_b));
    });

    // Selecting Box A connects ONLY Box A; Box B remains idle.
    view.update_in(cx, |view, _, _| {
        view.selected_endpoint = 1;
    });
    assert!(wait_poll(&view, cx, &host_a));
    view.update_in(cx, |view, _, _| {
        assert!(view.core_terminals.sheprd_connected(&host_a));
        assert!(view.core_terminals.sheprd_hub_idle_on(&host_b));
    });

    // Switching back to Core and opening a `sheprd-*` tab on Box B triggers Box B on demand.
    view.update_in(cx, |view, _, _| {
        view.config.terminal_backend = TerminalBackend::Core;
        view.core_terminals.show_on_host_for_test(
            TabId::test(99),
            host_b.clone(),
            TerminalId::new("sheprd-remote-1").unwrap(),
        );
    });
    assert!(wait_poll(&view, cx, &host_b));
    assert_eq!(*dialed.lock().unwrap(), vec![Host::Local, host_a, host_b]);
}

#[gpui::test]
fn remote_sheprd_old_multiplex_version_fails_cleanly_and_notifies_waiter(cx: &mut TestAppContext) {
    let scope = Scope::endpoint("ssh:legacy");
    let remote_host = Host::Remote(scope.clone());
    let target = ConnectTarget::Ssh {
        target: "legacy".into(),
        session: "default".into(),
    };
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_cb = Arc::clone(&attempts);

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:legacy".into(),
            "Legacy".into(),
            target.clone(),
            true,
        ));
        view.core_terminals
            .sheprd_hub
            .set_connector_for_test(move |_, _, _| {
                attempts_cb.fetch_add(1, Ordering::Relaxed);
                Err(map_remote_mux_error(sheprd_daemon::Error::Mux(
                    MuxError::Version(2),
                )))
            });
        view
    });

    let (tx, rx) = mpsc::sync_channel(1);
    view.update_in(cx, |view, _, cx| {
        view.core_terminals.next_start_reply = Some(tx);
        assert!(view.start_on_provider(
            Purpose::Tab {
                focus: false,
                scope: scope.clone(),
                workspace: "space-1".into(),
                group: None,
            },
            Spawn::default(),
            None,
            Some(TerminalBackend::Sheprd),
            cx,
        ));
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut reply = None;
    while Instant::now() < deadline {
        view.update_in(cx, |view, window, cx| {
            view.poll_core_hubs(window, cx);
        });
        if let Ok(got) = rx.try_recv() {
            reply = Some(got);
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    let err = reply
        .expect("waiter must receive an error when remote multiplex v3 is unsupported")
        .expect_err("legacy multiplex v2 must fail cleanly");
    assert!(err.contains("multiplex v2"), "{err}");
    assert!(err.contains("v3 required"), "{err}");
    assert_eq!(attempts.load(Ordering::Relaxed), 1);
    view.update_in(cx, |view, _, _| {
        assert!(!view.core_terminals.sheprd_connected(&remote_host));
        assert!(view.core_terminals.wanted.is_empty());
    });
}

#[gpui::test]
fn sheprd_hub_replaces_stale_ssh_backend_when_shared_generation_changes(cx: &mut TestAppContext) {
    use std::sync::atomic::AtomicU64;

    let scope = Scope::endpoint("ssh:alias-box");
    let remote_host = Host::Remote(scope.clone());
    let target = ConnectTarget::Ssh {
        target: "alias-box".into(),
        session: "default".into(),
    };
    let generation = Arc::new(AtomicU64::new(1));
    let gen_read = Arc::clone(&generation);
    let gen_connect = Arc::clone(&generation);

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:alias-box".into(),
            "Alias Box".into(),
            target.clone(),
            true,
        ));
        view.config.terminal_backend = TerminalBackend::Sheprd;
        view.selected_endpoint = 1;
        view.core_terminals
            .sheprd_hub
            .set_ssh_generation_for_test(move |_| gen_read.load(Ordering::Acquire));
        view.core_terminals
            .sheprd_hub
            .set_connector_for_test(move |host, _, _| {
                let g = gen_connect.load(Ordering::Acquire);
                Ok(fake_sheprd_backend(&format!(
                    "boot-{}-gen-{g}",
                    host.endpoint()
                )))
            });
        view
    });

    let wait_boot = |view: &gpui::Entity<crate::SheprdWindow>,
                     cx: &mut gpui::VisualTestContext,
                     expected_boot: &str| {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let boot = view.update_in(cx, |view, window, cx| {
                view.poll_core_hubs(window, cx);
                view.core_terminals
                    .sheprd_backend_of(&remote_host)
                    .map(|b| b.client().welcome().boot_id.as_str().to_owned())
            });
            if boot.as_deref() == Some(expected_boot) {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    };

    // Initial connection binds to generation 1.
    assert!(wait_boot(&view, cx, "boot-ssh:alias-box-gen-1"));

    // Simulate SSH master reconnect pointing the alias at a new machine (gen 2).
    generation.store(2, Ordering::Release);

    // Even before the next poll, `sheprd_backend_of` refuses to hand out the
    // stale generation-1 backend so no new work reaches the old machine.
    view.update_in(cx, |view, _, _| {
        assert!(
            view.core_terminals
                .sheprd_backend_of(&remote_host)
                .is_none()
        );
    });

    // Polling retires the stale backend and connects cleanly on generation 2.
    assert!(wait_boot(&view, cx, "boot-ssh:alias-box-gen-2"));
}

#[gpui::test]
fn start_before_poll_after_ssh_generation_change_still_stales_existing_panes(
    cx: &mut TestAppContext,
) {
    use std::sync::atomic::AtomicU64;

    let scope = Scope::endpoint("ssh:alias-box");
    let remote_host = Host::Remote(scope.clone());
    let target = ConnectTarget::Ssh {
        target: "alias-box".into(),
        session: "default".into(),
    };
    let generation = Arc::new(AtomicU64::new(1));
    let gen_read = Arc::clone(&generation);
    let gen_connect = Arc::clone(&generation);

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:alias-box".into(),
            "Alias Box".into(),
            target.clone(),
            true,
        ));
        view.config.terminal_backend = TerminalBackend::Sheprd;
        view.selected_endpoint = 1;
        view.core_terminals
            .sheprd_hub
            .set_ssh_generation_for_test(move |_| gen_read.load(Ordering::Acquire));
        view.core_terminals
            .sheprd_hub
            .set_connector_for_test(move |host, _, _| {
                let g = gen_connect.load(Ordering::Acquire);
                Ok(fake_sheprd_backend(&format!(
                    "boot-{}-gen-{g}",
                    host.endpoint()
                )))
            });
        view
    });

    // Establish gen-1 backend and attach an existing Sheprd pane view on that host.
    let gen1_client = {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut found = None;
        while Instant::now() < deadline {
            found = view.update_in(cx, |view, window, cx| {
                view.poll_core_hubs(window, cx);
                view.core_terminals
                    .sheprd_backend_of(&remote_host)
                    .map(|b| b.client().clone())
            });
            if found.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        found.expect("gen-1 backend must connect")
    };

    let tab = TabId::test(42);
    let tid = TerminalId::new("sheprd-existing-1").unwrap();
    let pane_view = view.update_in(cx, |view, _, cx| {
        view.core_terminals
            .show_on_host_for_test(tab, remote_host.clone(), tid.clone());
        let pane = crate::core_terminals::tests::scripted_view(tid.as_str(), cx);
        view.core_terminals
            .views
            .insert((tab, tid.clone()), pane.clone());
        assert!(!pane.read(cx).is_stale());
        pane
    });

    // SSH alias reconnects to a new machine (generation 2).
    generation.store(2, Ordering::Release);

    // User starts a new terminal BEFORE the next hub poll runs: `ensure_connected`
    // replaces Ready(gen 1) with Connecting(gen 2) and closes gen-1 immediately.
    view.update_in(cx, |view, _, cx| {
        assert!(view.start_on_provider(
            Purpose::Tab {
                focus: false,
                scope: scope.clone(),
                workspace: "space-1".into(),
                group: None,
            },
            Spawn::default(),
            None,
            Some(TerminalBackend::Sheprd),
            cx,
        ));
    });
    assert!(
        !gen1_client.is_connected(),
        "superseded gen-1 client must be closed immediately"
    );

    // Give gen-2 connector time to finish BEFORE polling so `poll()` sees
    // `Connecting -> Ready` directly in the same tick.
    thread::sleep(Duration::from_millis(50));

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_gen2 = false;
    while Instant::now() < deadline {
        saw_gen2 = view.update_in(cx, |view, window, cx| {
            view.poll_core_hubs(window, cx);
            view.core_terminals
                .sheprd_backend_of(&remote_host)
                .is_some_and(|b| {
                    b.client().welcome().boot_id.as_str() == "boot-ssh:alias-box-gen-2"
                })
        });
        if saw_gen2 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(saw_gen2, "gen-2 backend must connect");
    cx.update(|_, cx| {
        assert!(
            pane_view.read(cx).is_stale(),
            "existing pane from gen 1 must be marked stale even when start_on_provider ran before poll"
        );
    });
}

#[cfg(unix)]
#[test]
fn remote_native_launch_skips_a_chat_only_helper_without_consuming_the_handshake() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    for (dir, help) in [
        (".herdr/bin", "sheprd-acp multiplex"),
        (".local/bin", "sheprd-acp daemon [serve]"),
    ] {
        let dir = home.path().join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("sheprd-acp");
        std::fs::write(
            &program,
            format!(
                r#"#!/bin/sh
if [ "$1" = --help ]; then
  read -r line || :
  echo '{help}'
  exit 0
fi
read -r line
echo "$0 $1 $SHEPRD_CHAT_MUX_VERSION $line"
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let command = format!("printf 'hello\\n' | ( {} )", remote_multiplex_v3_script());
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", &command])
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "{}/.local/bin/sheprd-acp multiplex 3 hello\n",
            home.path().display()
        )
    );
}
