#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::protocol::{BrowserOpen, Caller, FeedbackRequest, MAX_WAIT_SECONDS, OpenedIn, Page};
use crate::socket::*;
use test_support::{Address, address};

mod cancellation;
mod framing;
#[cfg(windows)]
mod pipe;
#[cfg(unix)]
mod unix;

fn open(url: &str) -> Request {
    Request::Open(BrowserOpen {
        page: Page::Url(url.into()),
        caller: Caller::default(),
        focus: true,
        placement: crate::protocol::Placement::Tab,
    })
}

/// Both ends of one connection: the server's, timeouts set, and a caller's.
fn pair() -> (Address, Connection, Connection) {
    let address = address();
    let listener = transport::Listener::bind(&address.path).unwrap();
    let client = transport::connect(&address.path, IO_TIMEOUT, IO_TIMEOUT).unwrap();
    let mut server = listener.accept().unwrap();
    server.prepare(IO_TIMEOUT).unwrap();
    (address, server, client)
}

#[test]
fn a_request_reaches_the_ui_and_its_answer_reaches_the_caller() {
    let address = address();
    let server = Server::bind(&address.path).unwrap();
    let caller = thread::spawn({
        let path = address.path.clone();
        move || call(&path, &open("https://a.test/"))
    });
    let incoming = server.next().unwrap();
    assert_eq!(incoming.request, open("https://a.test/"));
    let expected = Response::Opened {
        opened_in: OpenedIn::Tab,
        workspace_id: Some("w_1".into()),
        placement: crate::protocol::Placement::Beside,
    };
    incoming.respond(expected.clone());
    assert_eq!(caller.join().unwrap().unwrap(), expected);
}

#[test]
fn malformed_and_oversized_requests_are_answered_without_the_ui() {
    let address = address();
    let server = Server::bind(&address.path).unwrap();
    // Exactly one byte over, so the server reads all of it and closing
    // never discards unread input, which some kernels answer with a reset.
    for request in [b"not json\n".to_vec(), vec![b'x'; MAX_MESSAGE + 1]] {
        let stream = transport::connect(&address.path, IO_TIMEOUT, IO_TIMEOUT).unwrap();
        (&stream).write_all(&request).unwrap();
        let response: Response = serde_json::from_slice(&read_line(&stream).unwrap()).unwrap();
        assert!(
            matches!(
                response,
                Response::Error {
                    code: ErrorCode::InvalidRequest,
                    ..
                }
            ),
            "{response:?}"
        );
    }
    assert!(server.drain().next().is_none());
}

#[test]
fn a_live_server_keeps_its_address() {
    let address = address();
    let _server = Server::bind(&address.path).unwrap();
    assert!(matches!(
        Server::bind(&address.path),
        Err(crate::Error::SocketInUse { .. })
    ));
}

#[test]
fn a_waiting_caller_does_not_hold_up_the_next_one() {
    let address = address();
    let server = Server::bind(&address.path).unwrap();
    let waiting = thread::spawn({
        let path = address.path.clone();
        move || {
            call(
                &path,
                &Request::Feedback(FeedbackRequest {
                    pane_id: "w_1:p1".into(),
                    daemon_socket: Some("/tmp/daemon.sock".into()),
                    wait_seconds: 30,
                    via: None,
                }),
            )
        }
    });
    let parked = server.next().unwrap();
    assert!(matches!(parked.request, Request::Feedback(_)));
    // While the first caller waits for the user, another is answered.
    let next = thread::spawn({
        let path = address.path.clone();
        move || call(&path, &open("https://a.test/"))
    });
    server.next().unwrap().respond(Response::Reloaded {
        tabs: 0,
        forwarded: false,
    });
    assert_eq!(
        next.join().unwrap().unwrap(),
        Response::Reloaded {
            tabs: 0,
            forwarded: false,
        }
    );
    parked.respond(Response::Feedback { text: None });
    assert_eq!(
        waiting.join().unwrap().unwrap(),
        Response::Feedback { text: None }
    );
}

#[test]
fn feedback_waits_are_bounded() {
    let wait = |wait_seconds| {
        answer_timeout(&Request::Feedback(FeedbackRequest {
            pane_id: "p".into(),
            daemon_socket: Some("/tmp/daemon.sock".into()),
            wait_seconds,
            via: None,
        }))
    };
    assert_eq!(wait(5), ANSWER_TIMEOUT + Duration::from_secs(5));
    assert_eq!(
        wait(u64::MAX),
        ANSWER_TIMEOUT + Duration::from_secs(MAX_WAIT_SECONDS)
    );
    assert_eq!(answer_timeout(&open("https://a.test/")), ANSWER_TIMEOUT);
}

#[test]
fn an_answer_over_the_bound_is_refused_and_its_notes_kept() {
    let address = address();
    let server = Server::bind(&address.path).unwrap();
    let request = FeedbackRequest {
        pane_id: "w_1:p1".into(),
        daemon_socket: Some("/tmp/daemon.sock".into()),
        wait_seconds: 0,
        via: None,
    };
    let caller = thread::spawn({
        let path = address.path.clone();
        let request = request.clone();
        move || call(&path, &Request::Feedback(request))
    });
    let notes = "n".repeat(MAX_MESSAGE);
    server.next().unwrap().respond(Response::Feedback {
        text: Some(notes.clone()),
    });
    assert!(matches!(
        caller.join().unwrap().unwrap(),
        Response::Error {
            code: ErrorCode::Failed,
            ..
        }
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(Event::Undelivered { text, .. }) = server.drain().next() {
            assert_eq!(text, notes, "the notes are kept again");
            break;
        }
        assert!(Instant::now() < deadline, "the notes were lost");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_missing_server_is_reported_as_unavailable() {
    let address = address();
    assert!(matches!(
        call(&address.path, &open("https://a.test/")),
        Err(crate::Error::Unavailable { .. })
    ));
}

#[test]
fn large_fleet_status_survives_a_slow_reader_across_socket_buffers() {
    use crate::protocol::{
        Call,
        fleet::{FleetOp, Reply},
    };
    use sheprd_remote_control::control::fleet::{HostKind, HostView, View};

    let (_address, server, client) = pair();
    let (sender, events) = mpsc::sync_channel(QUEUE);
    let worker = thread::spawn(move || serve(&server, &sender));
    let request = Request::Fleet(Call {
        caller: Caller::default(),
        op: FleetOp::Status,
    });
    write_line(&client, &request).unwrap();
    let Event::Request(incoming) = events.recv_timeout(IO_TIMEOUT).unwrap() else {
        panic!("expected fleet request");
    };
    assert_eq!(incoming.request, request);
    let hosts = (0..64)
        .map(|i| HostView {
            id: format!("{i:064x}"),
            name: format!("développeur-{i}"),
            kind: HostKind::Member,
            user: "dev".into(),
            added_by: format!("{i:064x}"),
            grants: (0..10).map(|j| format!("{j:064x}")).collect(),
            relays: vec!["https://relay.example".into()],
            target: None,
            direct_target: None,
            ssh_host_keys: Vec::new(),
            rev: 1,
            held: false,
            flagged: false,
        })
        .collect();
    let view = View {
        fleet: "f".repeat(64),
        me: "0".repeat(64),
        members: Vec::new(),
        hosts,
        removed: 0,
        pending: 0,
        heads: Vec::new(),
        equivocating: Vec::new(),
        suspended: Vec::new(),
        locators: Vec::new(),
        hosted: None,
        tunneled: Vec::new(),
        online: Vec::new(),
        anchor: None,
        follow_parent: None,
        followers: Vec::new(),
        active_relays: Default::default(),
        full: None,
        split: None,
        stuck_since_ms: None,
    };
    let expected = Response::Fleet {
        reply: Reply::Status {
            view: Some(Box::new(view)),
            error: None,
        },
    };
    let bytes = serde_json::to_vec(&expected).unwrap();
    assert!(bytes.len() > 3 * 8192 && fits(&expected));
    incoming.respond(expected);
    // Let the writer fill the socket before draining it in small reads.
    thread::sleep(Duration::from_millis(25));
    let mut reader = BufReader::with_capacity(1024, &client);
    let mut received = Vec::new();
    reader.read_until(b'\n', &mut received).unwrap();
    assert_eq!(received.pop(), Some(b'\n'));
    assert_eq!(received.len(), bytes.len());
    assert_eq!(received, bytes);
    worker.join().unwrap();
}
