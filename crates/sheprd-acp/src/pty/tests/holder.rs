#[cfg(unix)]
#[test]
fn in_process_holder_roundtrip_via_pty_holder_client() {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    use sheprd_daemon::{
        boot::BootId,
        holder_protocol::{HolderToDaemon, TerminalId},
    };

    use crate::pty::{
        client::PtyHolderClient,
        holder::{HolderConfig, run},
    };

    let tmp = tempfile::tempdir().unwrap();
    let socket_path = tmp.path().join("ptys").join("t-client.sock");
    let scrollback_dir = tmp.path().join("scrollback").join("t-client");
    let cwd = tmp.path().to_path_buf();
    let terminal_id = TerminalId::new("t-client").unwrap();
    let boot_id = BootId::new("boot-client-1").unwrap();

    let cfg = HolderConfig {
        announce_ready: false,
        argv: vec!["/bin/sh".to_owned(), "+m".to_owned(), "-s".to_owned()],
        boot_id: boot_id.clone(),
        cols: 80,
        cwd,
        detach: false,
        env: Vec::new(),
        restore_banner: Some("--- restored banner ---".to_owned()),
        rows: 24,
        scrollback_dir,
        session_helper: None,
        socket_path: socket_path.clone(),
        terminal_id: terminal_id.clone(),
    };

    let server = thread::spawn(move || run(cfg));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut client = loop {
        match PtyHolderClient::connect(&socket_path, Duration::from_millis(50)) {
            Ok(client) => break client,
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            Err(error) => panic!("failed to connect to in-process holder: {error}"),
        }
    };

    assert_eq!(client.hello().terminal_id, terminal_id);
    assert_eq!(client.hello().boot_id, boot_id);

    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client.resize(96, 28, 0, 0).unwrap();
    client
        .send_input(b"printf 'HELLO_%s\\n' 'CLIENT_ROUNDTRIP'\n")
        .unwrap();

    let mut out = Vec::new();
    let read_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < read_deadline {
        if let Some(HolderToDaemon::Output { bytes, .. }) = client.read_frame().unwrap() {
            out.extend_from_slice(&bytes);
            if String::from_utf8_lossy(&out).contains("HELLO_CLIENT_ROUNDTRIP") {
                break;
            }
        }
    }
    assert!(String::from_utf8_lossy(&out).contains("HELLO_CLIENT_ROUNDTRIP"));

    // Read scrollback via PtyHolderClient.
    client.request_scrollback(65536).unwrap();
    let mut sb = Vec::new();
    while Instant::now() < read_deadline {
        if let Some(HolderToDaemon::ScrollbackChunk { bytes, eof, .. }) =
            client.read_frame().unwrap()
        {
            sb.extend_from_slice(&bytes);
            if eof {
                break;
            }
        }
    }
    assert!(String::from_utf8_lossy(&sb).contains("--- restored banner ---"));
    assert!(String::from_utf8_lossy(&sb).contains("HELLO_CLIENT_ROUNDTRIP"));

    client.shutdown(false).unwrap();
    client.close();
    server.join().unwrap().unwrap();
}

#[test]
fn pty_input_queue_enforces_fifo_and_bounds_without_silent_drops() {
    use crate::pty::input_queue::{InputQueueError, PtyInputQueue};

    let queue = PtyInputQueue::with_limits(2, 8);
    assert_eq!(queue.push(b"abcd".to_vec()), Ok(()));
    assert_eq!(queue.push(b"efgh".to_vec()), Ok(()));
    // Chunk limit reached: returns explicit Full instead of dropping silently.
    assert_eq!(queue.push(b"x".to_vec()), Err(InputQueueError::Full));

    assert_eq!(queue.pop(), Some(b"abcd".to_vec()));
    // Byte limit check: 4 bytes left, 5 bytes must fail with Full.
    assert_eq!(queue.push(b"12345".to_vec()), Err(InputQueueError::Full));
    assert_eq!(queue.push(b"1234".to_vec()), Ok(()));

    assert_eq!(queue.pop(), Some(b"efgh".to_vec()));
    assert_eq!(queue.pop(), Some(b"1234".to_vec()));

    queue.close();
    assert_eq!(queue.push(b"a".to_vec()), Err(InputQueueError::Closed));
    assert_eq!(queue.pop(), None);
}
