use super::super::core::CoreTarget;
use super::*;
use std::{collections::BTreeMap, ffi::OsString};

fn abs(path: &str) -> PathBuf {
    std::env::current_dir().unwrap().join(path)
}

#[test]
fn choose_backend_prefers_injected_core_over_inherited_herdr1() {
    assert_eq!(choose_backend(true, true, false), PaneBackend::Core);
    assert_eq!(choose_backend(false, true, false), PaneBackend::Core);
    assert_eq!(choose_backend(true, true, true), PaneBackend::Tmux);
    assert_eq!(choose_backend(false, true, true), PaneBackend::Tmux);
    assert_eq!(choose_backend(true, false, false), PaneBackend::Herdr1);
    assert_eq!(choose_backend(true, false, true), PaneBackend::Herdr1);
    assert_eq!(choose_backend(false, false, true), PaneBackend::Tmux);
    assert_eq!(choose_backend(false, false, false), PaneBackend::None);
}

#[test]
fn core_target_reads_only_injected_terminal_identity() {
    let socket = abs("core.sock");
    let full = BTreeMap::from([
        ("HC_TERMINAL_ID", OsString::from("t9")),
        ("HC_TERMINAL_SOCKET", socket.as_os_str().to_os_string()),
    ]);
    assert_eq!(
        CoreTarget::from_var(|key| full.get(key).cloned()),
        Some(CoreTarget {
            terminal: "t9".to_owned(),
            socket: socket.clone(),
        })
    );

    let cases = [
        BTreeMap::from([("HC_TERMINAL_SOCKET", socket.as_os_str().to_os_string())]),
        BTreeMap::from([
            ("HC_TERMINAL_ID", OsString::from("")),
            ("HC_TERMINAL_SOCKET", socket.as_os_str().to_os_string()),
        ]),
        BTreeMap::from([
            ("HC_TERMINAL_ID", OsString::from("box/t9")),
            ("HC_TERMINAL_SOCKET", socket.as_os_str().to_os_string()),
        ]),
        BTreeMap::from([
            ("HC_TERMINAL_ID", OsString::from("t9")),
            ("HC_TERMINAL_SOCKET", OsString::from("relative.sock")),
        ]),
        BTreeMap::from([
            ("HC_TERMINAL_ID", OsString::from("t9")),
            ("HC_SOCKET", socket.as_os_str().to_os_string()),
        ]),
    ];
    for env in cases {
        assert_eq!(CoreTarget::from_var(|key| env.get(key).cloned()), None);
    }
}

#[test]
fn on_core_does_nothing_without_an_endpoint() {
    assert!(Reporter::on_core(None, false).unwrap().is_none());
}

#[cfg(unix)]
mod socket_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::unix::net::{UnixListener, UnixStream},
        path::Path,
        sync::atomic::{AtomicUsize, Ordering},
        time::Instant,
    };

    const ENDPOINT: &str = "0123456789abcdef0123456789abcdef";
    const OLD_ENDPOINT: &str = "fedcba9876543210fedcba9876543210";

    const FAST_RETRY: &[Duration] = &[
        Duration::from_millis(20),
        Duration::from_millis(20),
        Duration::from_millis(20),
    ];
    const LONG_RETRY: &[Duration] = &[Duration::from_secs(30)];

    fn read_frame(stream: &mut UnixStream) -> Option<Value> {
        let mut header = [0u8; 9];
        stream.read_exact(&mut header).ok()?;
        let len = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).ok()?;
        serde_json::from_slice(&payload).ok()
    }

    fn write_frame(stream: &mut UnixStream, message: &Value) {
        let payload = serde_json::to_vec(message).unwrap();
        let mut header = [0u8; 9];
        header[0..4].copy_from_slice(&0u32.to_le_bytes());
        header[4] = 0; // Kind::Data
        header[5..9].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        stream.write_all(&header).unwrap();
        stream.write_all(&payload).unwrap();
        stream.flush().unwrap();
    }

    fn answer_hello(stream: &mut UnixStream) {
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let methods: Vec<_> = sheprd_core_client::Method::ALL
            .iter()
            .map(|method| method.as_str())
            .collect();
        let reply = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "result": {
                "generation": 1,
                "version": "0.1.22",
                "framed": true,
                "features": [],
                "core": {"id": "c0ffee", "name": "box"},
                "methods": methods,
            }
        });
        let mut bytes = serde_json::to_vec(&reply).unwrap();
        bytes.push(b'\n');
        stream.write_all(&bytes).unwrap();
        stream.flush().unwrap();
    }

    fn start_fake_core(
        dir: &Path,
        handler: impl Fn(usize, &Value) -> Value + Send + Sync + 'static,
    ) -> (PathBuf, crossbeam_channel::Receiver<Value>) {
        let socket = dir.join("core.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let handler = Arc::new(handler);
        let calls = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    break;
                };
                let tx = tx.clone();
                let handler = Arc::clone(&handler);
                let calls = Arc::clone(&calls);
                thread::spawn(move || {
                    answer_hello(&mut stream);
                    while let Some(request) = read_frame(&mut stream) {
                        let index = calls.fetch_add(1, Ordering::Relaxed);
                        let _ = tx.send(request.clone());
                        let result = handler(index, &request);
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": request["id"],
                            "result": result,
                        });
                        write_frame(&mut stream, &reply);
                    }
                });
            }
        });
        (socket, rx)
    }

    fn terminal_json(address: &str, pid: i32, foreground: Option<Value>, labels: Value) -> Value {
        json!({
            "address": address,
            "argv": ["sh"],
            "cols": 80,
            "cwd": "/tmp",
            "foreground": foreground,
            "labels": labels,
            "pid": pid,
            "rows": 24,
            "state": "live",
        })
    }

    #[test]
    fn publishes_acp_label_when_direct_process_owns_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, rx) =
            start_fake_core(dir.path(), |_, request| match request["method"].as_str() {
                Some("terminal.list") => json!({
                    "terminals": [terminal_json("t9", 4242, None, json!({}))]
                }),
                Some("terminal.label") => terminal_json("t9", 4242, None, json!({"acp": ENDPOINT})),
                other => panic!("unexpected method {other:?}"),
            });
        let reporter = Reporter::start_core(
            CoreTarget {
                terminal: "t9".to_owned(),
                socket,
            },
            Some(ENDPOINT.to_owned()),
            4242,
            FAST_RETRY,
        )
        .unwrap();
        let list = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(list["method"], "terminal.list");
        let label = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(label["method"], "terminal.label");
        assert_eq!(
            label["params"],
            json!({"terminal": "t9", "labels": {"acp": ENDPOINT}})
        );
        reporter.close();
    }

    #[test]
    fn skips_label_write_when_terminal_already_carries_same_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, rx) = start_fake_core(dir.path(), |_, request| {
            assert_eq!(request["method"], "terminal.list");
            json!({
                "terminals": [terminal_json("t9", 4242, None, json!({"acp": ENDPOINT}))]
            })
        });
        let reporter = Reporter::start_core(
            CoreTarget {
                terminal: "t9".to_owned(),
                socket,
            },
            Some(ENDPOINT.to_owned()),
            4242,
            FAST_RETRY,
        )
        .unwrap();
        let list = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(list["method"], "terminal.list");
        reporter.close();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn retries_until_shell_foreground_updates_and_overwrites_stale_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, rx) = start_fake_core(dir.path(), |call, request| {
            match request["method"].as_str() {
                Some("terminal.list") if call == 0 => json!({
                    "terminals": [terminal_json(
                        "t9",
                        100,
                        Some(json!({"pid": 100, "name": "zsh"})),
                        json!({"acp": OLD_ENDPOINT}),
                    )]
                }),
                Some("terminal.list") => json!({
                    "terminals": [terminal_json(
                        "t9",
                        100,
                        Some(json!({"pid": 4242, "name": "sheprd-acp"})),
                        json!({"acp": OLD_ENDPOINT}),
                    )]
                }),
                Some("terminal.label") => terminal_json(
                    "t9",
                    100,
                    Some(json!({"pid": 4242, "name": "sheprd-acp"})),
                    json!({"acp": ENDPOINT}),
                ),
                other => panic!("unexpected method {other:?}"),
            }
        });
        let reporter = Reporter::start_core(
            CoreTarget {
                terminal: "t9".to_owned(),
                socket,
            },
            Some(ENDPOINT.to_owned()),
            4242,
            FAST_RETRY,
        )
        .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap()["method"],
            "terminal.list"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap()["method"],
            "terminal.list"
        );
        let label = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(label["method"], "terminal.label");
        assert_eq!(
            label["params"],
            json!({"terminal": "t9", "labels": {"acp": ENDPOINT}})
        );
        reporter.close();
    }

    #[test]
    fn refuses_to_clobber_another_chat_holding_inherited_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, rx) = start_fake_core(dir.path(), |_, request| {
            assert_eq!(request["method"], "terminal.list");
            json!({
                "terminals": [terminal_json(
                    "t9",
                    100,
                    Some(json!({"pid": 9999, "name": "sheprd-acp"})),
                    json!({"acp": OLD_ENDPOINT}),
                )]
            })
        });
        let reporter = Reporter::start_core(
            CoreTarget {
                terminal: "t9".to_owned(),
                socket,
            },
            Some(ENDPOINT.to_owned()),
            4242,
            FAST_RETRY,
        )
        .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap()["method"],
            "terminal.list"
        );
        reporter.close();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn close_wakes_pending_retry_promptly() {
        let dir = tempfile::tempdir().unwrap();
        let reporter = Reporter::start_core(
            CoreTarget {
                terminal: "t9".to_owned(),
                socket: dir.path().join("missing.sock"),
            },
            Some(ENDPOINT.to_owned()),
            4242,
            LONG_RETRY,
        )
        .unwrap();
        thread::sleep(Duration::from_millis(30));
        let started = Instant::now();
        reporter.close();
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn waits_for_late_bound_endpoint_then_publishes_acp_label() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, rx) =
            start_fake_core(dir.path(), |_, request| match request["method"].as_str() {
                Some("terminal.list") => json!({
                    "terminals": [terminal_json("t9", 4242, None, json!({}))]
                }),
                Some("terminal.label") => terminal_json("t9", 4242, None, json!({"acp": ENDPOINT})),
                other => panic!("unexpected method {other:?}"),
            });
        let reporter = Reporter::start_core(
            CoreTarget {
                terminal: "t9".to_owned(),
                socket,
            },
            None,
            4242,
            FAST_RETRY,
        )
        .unwrap();
        let handle = reporter.handle();
        thread::sleep(Duration::from_millis(30));
        assert!(rx.try_recv().is_err());
        handle.endpoint(ENDPOINT.to_owned());
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap()["method"],
            "terminal.list"
        );
        let label = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(label["method"], "terminal.label");
        assert_eq!(
            label["params"],
            json!({"terminal": "t9", "labels": {"acp": ENDPOINT}})
        );
        reporter.close();
    }

    #[test]
    fn close_wakes_core_reporter_waiting_for_late_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let reporter = Reporter::start_core(
            CoreTarget {
                terminal: "t9".to_owned(),
                socket: dir.path().join("missing.sock"),
            },
            None,
            4242,
            LONG_RETRY,
        )
        .unwrap();
        let started = Instant::now();
        reporter.close();
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
