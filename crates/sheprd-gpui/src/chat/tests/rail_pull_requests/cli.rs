//! Confirm the fallback through the real rail controls, PR read and mutation
//! worker. Only gh's account and the GitHub endpoint are fixtures.
use super::*;
use crate::{chat::rail_merge::MERGE_CLI, github::Profile};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const PR: &str = "https://github.com/example/project/pull/8";

#[gpui::test]
fn confirming_with_the_same_account_reads_and_merges_once_with_the_cli_token(
    cx: &mut TestAppContext,
) {
    let (flash, requests) = confirm(cx, "Mona");
    assert!(flash.contains("Merged pull request #8"), "{flash}");
    let [(read_cli, read), (merge_cli, merge)] = requests.as_slice() else {
        panic!(
            "expected one read and one merge, got {} requests",
            requests.len()
        )
    };
    assert!(*read_cli && *merge_cli, "both requests must use gh");
    assert!(read["query"].as_str().unwrap().starts_with("query"));
    assert_eq!(
        read["variables"],
        json!({"owner":"example","repo":"project","number":8})
    );
    assert!(
        merge["query"]
            .as_str()
            .unwrap()
            .contains("mergePullRequest(")
    );
    assert_eq!(
        merge["variables"],
        json!({"id":"PR_fresh8","method":"SQUASH","head":HEAD})
    );
}

#[gpui::test]
fn confirming_with_a_different_account_never_contacts_the_repository(cx: &mut TestAppContext) {
    let (flash, requests) = confirm(cx, "hubot");
    assert!(flash.contains("different account"), "{flash}");
    assert!(requests.is_empty());
}

fn confirm(cx: &mut TestAppContext, login: &str) -> (String, Vec<(bool, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let app = format!("ghu_rail_{}", address.port());
    let cli = format!("gho_rail_{}", address.port());
    for token in [&app, &cli] {
        crate::github::fake_graphql(token, format!("http://{address}/graphql"));
    }
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    view.update(cx, |view, _| {
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        let tree = snapshot.workspaces[0].worktree.as_mut().unwrap();
        tree.key = crate::sidebar::layout_tests::REPO_KEY.into();
    });
    let program = Program::new();
    let ServerMessage::Snapshot {
        cursor,
        mut transcript,
    } = idle(vec![agent(1, "Opened it.")])
    else {
        unreachable!()
    };
    let mut pull = PullRequest::parse(PR).unwrap();
    pull.actions = vec![PullRequestAction::Created];
    transcript.pull_requests = vec![pull];
    let _stream = attach_with(
        &view,
        &program,
        ServerMessage::Snapshot { cursor, transcript },
        cx,
    );
    view.update(cx, |view, cx| {
        // Sign in only once the chat is attached so its initial prefetch
        // can't race the action or count as a request from the button.
        view.menu.github = crate::github::Auth::connected_fixture();
        view.menu.github.profile = Some(Profile::fixture("mona", Arc::new(app.into()), &[]));
        view.rail_merge.seed_cli_profile(Profile::fixture(
            login,
            Arc::new(cli.clone().into()),
            &[],
        ));
        let pr = crate::pull_request::green_fixture().unwrap();
        view.rail_merge.seed_denied_merge(&pr);
        view.seed_chat_own_pull_request("w1:p1", pr);
        cx.notify();
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    // Dropping the sender also stops the server if an assertion fails.
    listener.set_nonblocking(true).unwrap();
    let (stop, done) = mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        loop {
            match listener.accept() {
                Ok((stream, _)) => requests.push(answer(stream, &cli)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if !matches!(
                        done.recv_timeout(Duration::from_millis(2)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
                Err(error) => panic!("{error}"),
            }
        }
        requests
    });
    for _ in 0..2 {
        let button = cx.debug_bounds(MERGE_CLI).expect("CLI merge control");
        cx.simulate_click(button.center(), Modifiers::default());
        cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    }
    let mut flash = String::new();
    wait_until(|| {
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            view.update_rail_merge(cx);
            if let Some((message, _)) = &view.flash {
                flash = message.text.to_string();
            }
        });
        flash.contains("Merged pull request") || flash.contains("Could not merge")
    });
    drop(stop);
    (flash, server.join().unwrap())
}

fn answer(mut stream: TcpStream, cli: &str) -> (bool, Value) {
    // On macOS the accepted socket inherits the listener's nonblocking mode.
    // Wait for the request even when accept wins the race with the first write.
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream.set_write_timeout(Some(WAIT)).unwrap();
    let mut reader = BufReader::new(&stream);
    let mut length = 0;
    let mut used_cli = false;
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            } else if name.eq_ignore_ascii_case("authorization") {
                used_cli = value.trim() == format!("Bearer {cli}");
            }
        }
    }
    assert!(length <= 64 * 1024);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    let reply = if request["query"].as_str().unwrap().starts_with("query") {
        json!({"data":{"repository":{"squashMergeAllowed":true,"pullRequest":{
            "number":8, "url":PR, "title":"Test", "state":"OPEN", "isDraft":false,
            "headRefName":"feature", "baseRefName":"main", "headRefOid":HEAD,
            "headRepositoryOwner":{"login":"example"}, "headRepository":{"name":"project"},
            "id":"PR_fresh8", "mergeStateStatus":"CLEAN", "updatedAt":"now",
            "additions":1, "deletions":0, "changedFiles":1
        }}}})
    } else {
        json!({"data":{"mergePullRequest":{"pullRequest":{"state":"MERGED","url":PR}}}})
    }
    .to_string();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
    (used_cli, request)
}
