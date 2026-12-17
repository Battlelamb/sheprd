//! Exercise the real control socket, including asynchronous path resolution and
//! parked requests, without talking to a running app, daemon or SSH host.
use super::*;
use crate::{
    browser::{Location, Scope, Store},
    control::{
        protocol::{
            Call, Caller, ErrorCode, Request, Response,
            locks::{LockOp, Reply},
        },
        server, socket,
    },
    core_terminals::panes::Panes,
    sidebar::layout_tests::fixture_window,
};
use sheprd_backend::TerminalId;
use std::thread::JoinHandle;

fn reply(result: JoinHandle<Response>) -> Reply {
    match result.join().unwrap() {
        Response::Lock { reply } => reply,
        other => panic!("expected lock response, got {other:?}"),
    }
}

pub(super) fn dispatch(
    cx: &mut gpui::TestAppContext,
    listener: &socket::Server,
    state: &mut server::State,
    caller: Caller,
    op: LockOp,
) -> JoinHandle<Response> {
    let path = listener.path().to_owned();
    let request = Request::Lock(Call { caller, op });
    let result = std::thread::spawn(move || socket::call(&path, &request).unwrap());
    let incoming = listener.next().unwrap();
    cx.update(|cx| server::serve(incoming, state, cx));
    cx.run_until_parked();
    cx.update(|cx| state.watches.serve(cx));
    result
}

fn tab(cx: &mut gpui::App, scope: Scope, terminal: &str, title: &str) {
    Store::update(cx, |store| {
        let panes = Panes::single(TerminalId::new(terminal).unwrap());
        let id = store
            .open(
                scope,
                "w0",
                Some(Location::core_terminal(panes, false)),
                None,
            )
            .unwrap();
        store.visited(id, None, Some(title));
    });
}

#[gpui::test]
fn local_siblings_contend_even_when_ssh_tabs_with_the_same_ids_came_first(
    cx: &mut gpui::TestAppContext,
) {
    let first = cx.add_window_view(fixture_window).0;
    let _second = cx.add_window_view(fixture_window).0;
    cx.update(|cx| {
        tab(cx, Scope::endpoint("ssh:a"), "t5q", "remote a");
        tab(cx, Scope::endpoint("ssh:b"), "t5q", "remote b");
        tab(cx, Scope::local(Path::new("a.sock")), "t5q", "local holder");
        tab(
            cx,
            Scope::local(Path::new("b.sock")),
            "t5g",
            "local sibling",
        );
        // Reverse order for the other ID: later SSH metadata must not win either.
        tab(cx, Scope::endpoint("ssh:a"), "t5g", "unrelated SSH tab");
    });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    std::fs::create_dir(&root).unwrap();
    let paths = || vec![root.join("shared.ts").display().to_string()];
    let claim = |wait_seconds| LockOp::Claim {
        paths: paths(),
        wait_seconds,
        reason: None,
        provenance: LockProvenance::Manual,
    };
    let release = || LockOp::Release {
        paths: paths(),
        all: false,
        hook_only: false,
    };
    let list = |all: bool| LockOp::List {
        root: (!all).then(|| root.display().to_string()),
        all,
        include_recent: false,
    };
    let address = socket::test_address();
    let listener = socket::Server::bind(&address.path).unwrap();
    let mut state = server::State::default();
    let mut send = |id: &str, op| {
        let caller = Caller {
            terminal_id: Some(id.into()),
            ..Caller::default()
        };
        dispatch(cx, &listener, &mut state, caller, op)
    };
    let holder = "t5q";
    let sibling = "t5g";
    assert!(matches!(
        reply(send(holder, claim(0))),
        Reply::Claimed { waited: false, .. }
    ));
    let Reply::Listed { locks, .. } = reply(send(sibling, list(true))) else {
        panic!()
    };
    assert_eq!(locks.len(), 1);
    let scoped = reply(send(sibling, list(false)));
    let check = |paths| LockOp::Check { paths };
    let checked = reply(send(sibling, check(paths())));
    let attempted = send(sibling, claim(0)).join().unwrap();
    assert_eq!(
        locks[0].endpoint, "local",
        "scoped: {scoped:?}, check: {checked:?}, claim: {attempted:?}"
    );
    assert_eq!(locks[0].owner.label.as_deref(), Some("local holder"));
    assert!(matches!(scoped, Reply::Listed { locks, .. } if locks.len() == 1));
    assert!(matches!(
        checked,
        Reply::Checked {
            available: false,
            ..
        }
    ));
    assert!(matches!(
        attempted,
        Response::Error {
            code: ErrorCode::Busy,
            ..
        }
    ));
    let other = dir.path().join("checkout-2/shared.ts");
    assert!(matches!(
        reply(send(sibling, check(vec![other.display().to_string()]))),
        Reply::Checked {
            available: true,
            ..
        }
    ));
    assert!(matches!(
        send(sibling, release()).join().unwrap(),
        Response::Error {
            code: ErrorCode::Busy,
            ..
        }
    ));
    let waiting = send(sibling, claim(30));
    let Reply::Listed { waiters, .. } = reply(send(holder, list(false))) else {
        panic!()
    };
    assert_eq!(waiters.len(), 1);
    assert_eq!(
        waiters[0].blocked_by[0].terminal_id.as_deref(),
        Some(holder)
    );
    assert!(
        matches!(reply(send(holder, release())), Reply::Released { paths } if paths.len() == 1)
    );
    // The parked request runs before release in the previous tick.
    cx.update(|cx| state.watches.serve(cx));
    assert!(
        matches!(reply(waiting), Reply::Claimed { waited: true, locks } if locks[0].owner.terminal_id.as_deref() == Some(sibling))
    );
    cx.update(|cx| {
        super::super::tick(cx);
        let (locks, _) =
            cx.default_global::<LockTable>()
                .list("local", None, false, Instant::now());
        assert_eq!(locks[0].owner.label.as_deref(), Some("local sibling"));
        let view = first.read(cx);
        for tab in cx.global::<Store>().tabs() {
            assert_eq!(
                view.core_tab_has_locks(tab, cx),
                tab.title == "local sibling"
            );
        }
    });
}

#[test]
fn identical_paths_and_terminal_ids_on_distinct_hosts_do_not_contend() {
    let mut table = LockTable::default();
    let now = Instant::now();
    let owner = OwnerKey::from_caller(&Caller {
        terminal_id: Some("t7".into()),
        ..Caller::default()
    })
    .unwrap();
    for endpoint in ["local", "ssh:a", "ssh:b"] {
        let req = ClaimRequest {
            endpoint: endpoint.into(),
            owner: owner.clone(),
            owner_meta: OwnerMeta::default(),
            paths: vec![path("/repo/shared.ts")],
            provenance: LockProvenance::Manual,
            reason: None,
            ttl: ClaimRequest::default_ttl(),
            waiter_sequence: None,
        };
        assert!(matches!(
            table.try_claim(req, now),
            ClaimOutcome::Granted(_)
        ));
    }
    table
        .release(Some("local"), &owner, &[], true, false, now)
        .unwrap();
    assert!(table.list("local", None, false, now).0.is_empty());
    assert_eq!(table.list("local", None, true, now).0.len(), 2);
}
