use super::*;

use std::io::{BufReader, BufWriter};

use sheprd_daemon::{
    boot::BootId,
    paths::DaemonPaths,
    protocol::{
        ClientFrame, ClientKind, CommandId, Hello, MULTIPLEX_V3, Op, REVISION as DAEMON_REVISION,
        ReplyBody, Request, ServerFrame, ShutdownKind, TerminalId, VERSION as DAEMON_VERSION,
        read_frame, write_frame,
    },
};

use super::super::{
    CHAT_MUX_VERSION_ENV, negotiated_version,
    v3::{OpenTarget, V3Mux, serve as serve_v3},
};

#[test]
fn version_negotiation_preserves_v1_v2_and_selects_v3() {
    // Unset -> v1
    assert_eq!(negotiated_version(|_| None), 1);
    // SHEPRD_MUX_VERSION=2 -> v2
    assert_eq!(
        negotiated_version(|k| (k == sheprd_chat_protocol::mux::VERSION_ENV).then(|| "2".into())),
        2
    );
    // SHEPRD_CHAT_MUX_VERSION=3 -> v3
    assert_eq!(
        negotiated_version(|k| (k == CHAT_MUX_VERSION_ENV).then(|| "3".into())),
        MULTIPLEX_V3
    );
    // SHEPRD_CHAT_MUX_VERSION takes precedence over SHEPRD_MUX_VERSION
    assert_eq!(
        negotiated_version(|k| match k {
            k if k == CHAT_MUX_VERSION_ENV => Some("3".into()),
            k if k == sheprd_chat_protocol::mux::VERSION_ENV => Some("2".into()),
            _ => None,
        }),
        MULTIPLEX_V3
    );
}

#[test]
fn v1_host_still_greets_v1_and_routes_chat_streams() {
    let dir = tempfile::Builder::new()
        .prefix("m1")
        .tempdir_in("/tmp")
        .unwrap();
    listen(dir.path(), ECHO, echo);
    let (from_client, to_host) = io::pipe().unwrap();
    let (from_host, to_client) = io::pipe().unwrap();
    let chat_dir = dir.path().to_owned();
    thread::spawn(move || {
        serve_with(
            Mux::host_v1(MAX_STREAMS),
            from_client,
            to_client,
            move |ep| Some(sheprd_chat_protocol::endpoint_path(&chat_dir, ep)),
        )
    });
    let mux = Mux::client();
    let sender = mux.clone();
    thread::spawn(move || sender.send_loop(to_host));
    let receiver = mux.clone();
    thread::spawn(move || receiver.receive_loop(from_host));
    let hello = mux.wait_hello(Duration::from_secs(5)).unwrap();
    assert_eq!(hello.version, sheprd_chat_protocol::mux::VERSION_V1);

    let stream = mux.open(&id(ECHO)).unwrap();
    stream.clone().write_all(b"v1ok").unwrap();
    let mut back = [0u8; 4];
    stream.clone().read_exact(&mut back).unwrap();
    assert_eq!(&back, b"v1ok");
    stream.close();
}

#[test]
fn v3_bridges_stream_zero_to_daemon_and_routes_chat_and_terminal_streams() {
    let temp = tempfile::Builder::new()
        .prefix("mx")
        .tempdir_in("/tmp")
        .unwrap();
    let daemon_paths = DaemonPaths::from_root(temp.path().join("d"));
    let chat_dir = temp.path().join("c");
    std::fs::create_dir_all(&chat_dir).unwrap();
    daemon_paths.ensure_layout().unwrap();

    // Start a real in-process `sheprd-acp daemon` for Stream 0!
    let mut daemon =
        crate::daemon::server::DaemonHandle::start(crate::daemon::server::DaemonConfig {
            paths: daemon_paths.clone(),
            boot_id: BootId::new("boot-mux-v3").unwrap(),
            pty_launcher: std::sync::Arc::new(crate::daemon::pty::ProcessPtyLauncher),
            chat_launcher: std::sync::Arc::new(crate::daemon::chat::ProcessChatLauncher),
            revival: crate::daemon::revival::RevivalConfig {
                network_probe: std::sync::Arc::new(|| true),
                ..Default::default()
            },
            in_process: true,
        })
        .unwrap();
    daemon.wait_for_revival();

    // Start a fake chat echo socket and a fake terminal PTY echo socket.
    listen(&chat_dir, ECHO, echo);
    let term_id = TerminalId::new("term-mux-42").unwrap();
    let pty_sock = daemon_paths.pty_socket_path(&term_id).unwrap();
    {
        let pty_listener = Listener::bind(&pty_sock).unwrap();
        thread::spawn(move || {
            while let Ok(conn) = pty_listener.accept() {
                thread::spawn(move || echo(conn));
            }
        });
    }

    // Wire v3 host <-> v3 client over pipes.
    let (from_client, to_host) = io::pipe().unwrap();
    let (from_host, to_client) = io::pipe().unwrap();
    let daemon_sock = daemon_paths.daemon_socket_path().unwrap();
    let chat_dir_clone = chat_dir.clone();
    let daemon_paths_clone = daemon_paths.clone();
    thread::spawn(move || {
        serve_v3(
            from_client,
            to_client,
            Some(daemon_sock),
            move |ep| Some(sheprd_chat_protocol::endpoint_path(&chat_dir_clone, ep)),
            move |tid| daemon_paths_clone.pty_socket_path(tid).ok(),
        )
    });

    let client_mux = V3Mux::client();
    let sender = client_mux.clone();
    thread::spawn(move || sender.send_loop(to_host));
    let receiver = client_mux.clone();
    thread::spawn(move || receiver.receive_loop(from_host));
    let hello = client_mux.wait_hello(Duration::from_secs(5)).unwrap();
    assert_eq!(hello.version, MULTIPLEX_V3);

    // 1. Stream 0 speaks `sheprd_daemon::protocol` directly to `daemon.sock`!
    let stream0 = client_mux.stream_zero();
    let mut s0_reader = BufReader::new(stream0.clone());
    let mut s0_writer = BufWriter::new(stream0.clone());
    write_frame(
        &mut s0_writer,
        &ClientFrame::Hello(Hello {
            client: ClientKind::Cli,
            version: DAEMON_VERSION,
            revision: DAEMON_REVISION,
            after_seq: None,
        }),
    )
    .unwrap();
    let welcome = read_frame::<_, ServerFrame>(&mut s0_reader)
        .unwrap()
        .unwrap();
    let ServerFrame::Welcome(w) = welcome else {
        panic!("expected daemon Welcome on Stream 0, got {welcome:?}");
    };
    assert_eq!(w.boot_id.as_str(), "boot-mux-v3");

    let ping_id = CommandId::random();
    write_frame(
        &mut s0_writer,
        &ClientFrame::Request(Request {
            id: ping_id,
            op: Op::Ping,
        }),
    )
    .unwrap();
    let pong = read_frame::<_, ServerFrame>(&mut s0_reader)
        .unwrap()
        .unwrap();
    let ServerFrame::Reply(reply) = pong else {
        panic!("expected daemon Reply on Stream 0");
    };
    assert_eq!(reply.id, ping_id);
    assert_eq!(reply.result, Ok(ReplyBody::Pong));

    // 2. StreamKind::Chat (0x01) opens and echoes through the chat endpoint socket.
    let chat_stream = client_mux.open(OpenTarget::Chat(id(ECHO))).unwrap();
    chat_stream.clone().write_all(b"chat-v3").unwrap();
    let mut chat_back = [0u8; 7];
    chat_stream.clone().read_exact(&mut chat_back).unwrap();
    assert_eq!(&chat_back, b"chat-v3");
    chat_stream.close();

    // 3. StreamKind::Terminal (0x02) opens and echoes through `pty_socket_path`.
    let term_stream = client_mux.open(OpenTarget::Terminal(term_id)).unwrap();
    term_stream.clone().write_all(b"pty-v3!").unwrap();
    let mut term_back = [0u8; 7];
    term_stream.clone().read_exact(&mut term_back).unwrap();
    assert_eq!(&term_back, b"pty-v3!");
    term_stream.close();

    // 4. Unreachable terminal stream refuses only that stream, leaving Stream 0 healthy.
    let missing_term = client_mux
        .open(OpenTarget::Terminal(
            TerminalId::new("no-such-pty").unwrap(),
        ))
        .unwrap();
    let err = missing_term.clone().read(&mut [0u8; 1]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused);
    missing_term.close();

    // Stream 0 still answers RPCs cleanly!
    let info_id = CommandId::random();
    write_frame(
        &mut s0_writer,
        &ClientFrame::Request(Request {
            id: info_id,
            op: Op::Info,
        }),
    )
    .unwrap();
    let info = read_frame::<_, ServerFrame>(&mut s0_reader)
        .unwrap()
        .unwrap();
    assert!(matches!(
        info,
        ServerFrame::Reply(r) if r.id == info_id && matches!(r.result, Ok(ReplyBody::Info(_)))
    ));

    client_mux.shutdown();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn v3_priority_lanes_deliver_high_priority_and_stream_zero_before_background() {
    use sheprd_chat_protocol::mux::Priority;

    // Build a v3 client + host pair over pipes without running the client send_loop yet,
    // wait for hello, open two streams, mark stream 1 as Background and stream 2 as High,
    // and verify SetPriority is accepted and streams stay healthy.
    let dir = tempfile::Builder::new()
        .prefix("mp")
        .tempdir_in("/tmp")
        .unwrap();
    listen(dir.path(), ECHO, echo);
    let (from_client, to_host) = io::pipe().unwrap();
    let (from_host, to_client) = io::pipe().unwrap();
    let chat_dir = dir.path().to_owned();
    thread::spawn(move || {
        serve_v3(
            from_client,
            to_client,
            None,
            move |ep| Some(sheprd_chat_protocol::endpoint_path(&chat_dir, ep)),
            |_| None,
        )
    });

    let client = V3Mux::client();
    let sender = client.clone();
    thread::spawn(move || sender.send_loop(to_host));
    let receiver = client.clone();
    thread::spawn(move || receiver.receive_loop(from_host));
    client.wait_hello(Duration::from_secs(5)).unwrap();

    let bg = client.open(OpenTarget::Chat(id(ECHO))).unwrap();
    bg.set_priority(Priority::Background);
    let hi = client.open(OpenTarget::Chat(id(ECHO))).unwrap();
    hi.set_priority(Priority::High);

    bg.clone().write_all(b"bg-msg").unwrap();
    hi.clone().write_all(b"hi-msg").unwrap();
    let mut b1 = [0u8; 6];
    let mut b2 = [0u8; 6];
    bg.clone().read_exact(&mut b1).unwrap();
    hi.clone().read_exact(&mut b2).unwrap();
    assert_eq!(&b1, b"bg-msg");
    assert_eq!(&b2, b"hi-msg");
    bg.close();
    hi.close();
    client.shutdown();

    // Deterministic lane ordering test: enqueue Background (stream 1), High (stream 2),
    // and Control (stream 0) without running send_loop, then verify dequeue order is
    // Stream 0 (control) -> Stream 2 (high) -> Stream 1 (background), and reprioritizing
    // stream 1 to High moves its queued frames ahead of stream 2 when stream 2 becomes Background.
    let (h_in, _c_out) = io::pipe().unwrap();
    let (c_in, h_out) = io::pipe().unwrap();
    let host = V3Mux::host(MAX_STREAMS);
    let client_q = V3Mux::client();
    let h_send = host.clone();
    let h_recv = host.clone();
    let c_recv = client_q.clone();
    thread::spawn(move || h_send.send_loop(h_out));
    thread::spawn(move || h_recv.receive_loop(h_in));
    thread::spawn(move || c_recv.receive_loop(c_in));
    client_q.wait_hello(Duration::from_secs(5)).unwrap();

    let s1 = client_q.open(OpenTarget::Chat(id(ECHO))).unwrap();
    let s2 = client_q.open(OpenTarget::Chat(id(ECHO))).unwrap();
    s1.set_priority(Priority::Background);
    s2.set_priority(Priority::High);
    let mut s0 = client_q.stream_zero();

    s1.clone().write_all(b"bg").unwrap();
    s2.clone().write_all(b"hi").unwrap();
    s0.write_all(b"ctrl").unwrap();

    // Stream 0 (control) preempts High (stream 2), which preempts Background (stream 1).
    assert_eq!(
        client_q.pop_queued_stream_events_for_test(),
        vec![(0, "data"), (2, "data"), (1, "data")]
    );

    // Enqueue stream 1 as Background, then promote it to High and demote stream 2 to Background.
    s1.clone().write_all(b"bg-then-hi").unwrap();
    s2.clone().write_all(b"hi-then-bg").unwrap();
    s1.set_priority(Priority::High);
    s2.set_priority(Priority::Background);
    assert_eq!(
        client_q.pop_queued_stream_events_for_test(),
        vec![(1, "data"), (2, "data")]
    );

    // Closing a stream with queued Data MUST enqueue Close strictly AFTER its Data
    // so peers drain every byte before closure instead of seeing post-Close Data.
    s2.clone().write_all(b"final-bytes").unwrap();
    s2.close();
    assert_eq!(
        client_q.pop_queued_stream_events_for_test(),
        vec![(2, "data"), (2, "close")]
    );

    host.shutdown();
    client_q.shutdown();
}

#[test]
fn closing_stream_with_queued_background_data_never_disconnects_sibling_streams() {
    use sheprd_chat_protocol::mux::Priority;

    let (h_in, c_out) = io::pipe().unwrap();
    let (c_in, h_out) = io::pipe().unwrap();
    let host = V3Mux::host(MAX_STREAMS);
    let client = V3Mux::client();
    let h_send = host.clone();
    let h_recv = host.clone();
    let c_recv = client.clone();
    thread::spawn(move || h_send.send_loop(h_out));
    thread::spawn(move || h_recv.receive_loop(h_in));
    thread::spawn(move || c_recv.receive_loop(c_in));
    client.wait_hello(Duration::from_secs(5)).unwrap();

    // Queue Data + Close on a background stream BEFORE starting client.send_loop
    // so both frames sit in the outbound queue simultaneously.
    let bg = client.open(OpenTarget::Chat(id(ECHO))).unwrap();
    let hi = client.open(OpenTarget::Chat(id(ECHO))).unwrap();
    bg.set_priority(Priority::Background);
    hi.set_priority(Priority::High);
    bg.clone().write_all(b"final-bg-output").unwrap();
    bg.close();
    hi.clone().write_all(b"sibling-still-alive").unwrap();

    let c_send = client.clone();
    thread::spawn(move || c_send.send_loop(c_out));

    let (_, mut h_bg) = host.accept().unwrap();
    let (_, mut h_hi) = host.accept().unwrap();
    let mut bg_received = Vec::new();
    h_bg.read_to_end(&mut bg_received).unwrap();
    assert_eq!(bg_received, b"final-bg-output");

    let mut hi_received = [0u8; 19];
    h_hi.read_exact(&mut hi_received).unwrap();
    assert_eq!(&hi_received, b"sibling-still-alive");

    hi.close();
    client.shutdown();
    host.shutdown();
}
