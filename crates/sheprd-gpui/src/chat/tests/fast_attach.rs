//! Fast remote ACP attach regressions: rank-first ordering, remote background
//! dial gating/pacing, cross-host `Resting`, proactive mux pre-warm, cold
//! `herdr-acp` loading UI (Herdr 1 & Herdr 2), header `Syncing…` indicator,
//! and local disk transcript cache hydration.

use super::{overlay, *};
use crate::{
    browser::TabId,
    chat::{
        cache::{CachedTranscript, Key, Limits, Store, TranscriptCache},
        chats::{ChatPane, LOCAL_LOADING_GRACE, MAX_REMOTE_BG_CONNECTING, REMOTE_BG_PACE},
        discovery,
        link::Link,
        session::Session,
    },
    core_terminals::panes::Panes,
    endpoint::Endpoint,
    sidebar::layout_tests::full_draw,
    state::ConnectionStatus,
};
use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
use sheprd_backend::{RunState, TerminalId, TerminalInfo};
use sheprd_chat_protocol::{EndpointId, TOKEN};
use sheprd_client::ConnectTarget;
use std::collections::BTreeMap;

const EP_A: &str = "0123456789abcdef0123456789abcdef";
const EP_B: &str = "fedcba9876543210fedcba9876543210";

fn remote_target(host: &str, pane: &str, endpoint: &str) -> Target {
    Target {
        endpoint: endpoint.parse::<EndpointId>().unwrap(),
        existing: None,
        pane_id: pane.into(),
        route: Route::Ssh(host.into()),
        surface: Surface::Herdr,
    }
}

fn local_target(pane: &str, endpoint: &str) -> Target {
    Target {
        endpoint: endpoint.parse::<EndpointId>().unwrap(),
        existing: None,
        pane_id: pane.into(),
        route: Route::Local,
        surface: Surface::Herdr,
    }
}

fn make_endpoint(id: &str, host: &str, pane: &str, ep: Option<&str>, online: bool) -> Endpoint {
    let mut endpoint = Endpoint::new(
        id.into(),
        host.into(),
        ConnectTarget::Ssh {
            target: host.into(),
            session: "default".into(),
        },
        true,
    );
    endpoint.never_connect();
    endpoint.live.status = if online {
        ConnectionStatus::Connected
    } else {
        ConnectionStatus::Disconnected
    };
    let mut snap = crate::sidebar::layout_tests::snapshot(1);
    snap.agents[0].pane_id = pane.into();
    snap.agents[0].tokens = ep
        .map(|ep| vec![(TOKEN.into(), ep.into())])
        .unwrap_or_default();
    snap.focused_pane_id = Some(pane.into());
    endpoint.live.snapshot = Some(Arc::new(snap));
    endpoint
}

#[test]
fn bounded_with_orders_targets_by_rank_with_snapshot_order_tiebreaker() {
    let route = Route::Ssh("penso@studio".into());
    let targets = vec![
        remote_target("penso@studio", "unseen_0", EP_A),
        remote_target("penso@studio", "recent_b", EP_A),
        remote_target("penso@studio", "on_screen_a", EP_A),
        remote_target("penso@studio", "holding", EP_A),
        remote_target("penso@studio", "focused", EP_A),
        remote_target("penso@studio", "on_screen_b", EP_A),
        remote_target("penso@studio", "unseen_1", EP_A),
    ];
    let rank = |pane: &str| match pane {
        "focused" => 0,
        "on_screen_a" | "on_screen_b" => 1,
        "holding" => 2,
        "recent_b" => 4,
        _ => u8::MAX,
    };
    let ordered = discovery::bounded_with(targets, rank, |r| *r == route);
    let ids: Vec<_> = ordered.iter().map(|t| t.pane_id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "focused",
            "on_screen_a",
            "on_screen_b",
            "holding",
            "recent_b",
            "unseen_0",
            "unseen_1",
        ]
    );
}

#[test]
fn remote_background_chats_wait_for_on_screen_then_stagger_within_cap() {
    let mut chats = Chats::default();
    let program = Program::new();
    let path = program.path.clone();
    let mut now = Instant::now();
    let targets = vec![
        remote_target("penso@studio", "focused", EP_A),
        remote_target("penso@studio", "bg1", EP_A),
        remote_target("penso@studio", "bg2", EP_A),
        remote_target("penso@studio", "bg3", EP_A),
    ];
    let mut dialed: Vec<String> = Vec::new();
    let reconcile = |chats: &mut Chats, dialed: &mut Vec<String>, now: Instant, visible: &str| {
        chats.reconcile_prioritized(
            targets.clone(),
            &targets,
            now,
            |target| target.pane_id == visible,
            &mut |target, since, resend| {
                dialed.push(target.pane_id.clone());
                Link::start(path.clone(), since, resend)
            },
        );
    };

    // Tick 1: only the on-screen focused remote pane dials; background panes wait.
    reconcile(&mut chats, &mut dialed, now, "focused");
    assert_eq!(dialed, ["focused"]);
    let (mut focused_stream, _) = program.accept();

    // Even after pacing interval, background panes still wait while focused is unsynced.
    now += REMOTE_BG_PACE * 2;
    reconcile(&mut chats, &mut dialed, now, "focused");
    assert_eq!(dialed, ["focused"]);

    // Focused becomes live -> first background pane dials immediately.
    send(&mut focused_stream, &welcome());
    send(&mut focused_stream, &snapshot(cursor(1, 0), Vec::new()));
    wait_until(|| {
        chats.poll(now, |p| p == "focused");
        chats.pane("focused").is_some_and(ChatPane::attached)
    });
    reconcile(&mut chats, &mut dialed, now, "focused");
    assert_eq!(dialed, ["focused", "bg1"]);
    let (mut bg1_stream, _) = program.accept();

    // Immediately after bg1 dials (before REMOTE_BG_PACE), bg2 waits.
    reconcile(&mut chats, &mut dialed, now, "focused");
    assert_eq!(dialed, ["focused", "bg1"]);

    // After REMOTE_BG_PACE, bg2 dials (reaching MAX_REMOTE_BG_CONNECTING == 2).
    assert_eq!(MAX_REMOTE_BG_CONNECTING, 2);
    now += REMOTE_BG_PACE;
    reconcile(&mut chats, &mut dialed, now, "focused");
    assert_eq!(dialed, ["focused", "bg1", "bg2"]);
    let (_bg2_stream, _) = program.accept();

    // Even after another REMOTE_BG_PACE, bg3 waits because 2 background chats are connecting.
    now += REMOTE_BG_PACE * 2;
    reconcile(&mut chats, &mut dialed, now, "focused");
    assert_eq!(dialed, ["focused", "bg1", "bg2"]);

    // If the user switches focus to bg3, it bypasses the background cap and dials immediately!
    reconcile(&mut chats, &mut dialed, now, "bg3");
    assert_eq!(dialed, ["focused", "bg1", "bg2", "bg3"]);
    let (_bg3_stream, _) = program.accept();

    // Once bg1 goes live, bg1 no longer holds a background slot.
    send(&mut bg1_stream, &welcome());
    send(&mut bg1_stream, &snapshot(cursor(2, 0), Vec::new()));
    wait_until(|| {
        chats.poll(now, |_| false);
        chats.pane("bg1").is_some_and(ChatPane::attached)
    });
}

#[test]
fn local_chats_are_not_gated_behind_each_other() {
    let mut chats = Chats::default();
    let program = Program::new();
    let path = program.path.clone();
    let now = Instant::now();
    let targets = vec![local_target("p1", EP_A), local_target("p2", EP_B)];
    let mut dialed = Vec::new();
    chats.reconcile_prioritized(
        targets.clone(),
        &targets,
        now,
        |target| target.pane_id == "p1",
        &mut |target, since, resend| {
            dialed.push(target.pane_id.clone());
            Link::start(path.clone(), since, resend)
        },
    );
    assert_eq!(dialed, ["p1", "p2"]);
}

#[test]
fn local_loading_grace_prevents_flash_while_remote_loads_immediately() {
    let mut chats = Chats::default();
    let program = Program::new();
    let path = program.path.clone();
    let t0 = Instant::now();
    let targets = vec![
        local_target("local_p", EP_A),
        remote_target("penso@studio", "remote_p", EP_B),
    ];
    chats.reconcile_prioritized(
        targets.clone(),
        &targets,
        t0,
        |_| true,
        &mut |_, since, resend| Link::start(path.clone(), since, resend),
    );
    let _s1 = program.accept();
    let _s2 = program.accept();

    // At t0: remote shows loading immediately; local waits out LOCAL_LOADING_GRACE.
    assert!(chats.pane("remote_p").unwrap().loading_at(t0));
    assert!(!chats.pane("local_p").unwrap().loading_at(t0));
    assert!(
        !chats
            .pane("local_p")
            .unwrap()
            .loading_at(t0 + LOCAL_LOADING_GRACE - Duration::from_millis(1))
    );

    // Once LOCAL_LOADING_GRACE passes, local transitions to loading and poll reports changed.
    let after_grace = t0 + LOCAL_LOADING_GRACE;
    assert!(chats.poll(after_grace, |_| true));
    assert!(chats.pane("local_p").unwrap().loading_at(after_grace));
}

#[gpui::test]
fn switching_hosts_rests_previous_host_chats_and_resumes_with_syncing_indicator(
    cx: &mut TestAppContext,
) {
    let (view, _peer, cx) = overlay::open(
        cx,
        ConnectTarget::Ssh {
            target: "penso@host-a".into(),
            session: "default".into(),
        },
    );
    let host_a_target = remote_target("penso@host-a", "w1:p1", EP_A);
    let host_b_target = remote_target("penso@host-b", "w1:p1", EP_B);
    view.update(cx, |view, _| {
        // Keep endpoint[0] as Host A and add endpoint[1] as connected Host B with the same pane id.
        view.endpoints[0].live = view.live.clone();
        view.endpoints.push(make_endpoint(
            "ssh:host-b",
            "penso@host-b",
            "w1:p1",
            Some(EP_B),
            true,
        ));
    });

    let program = Program::new();
    let path = program.path.clone();
    let poll_with_record = |cx: &mut VisualTestContext| {
        let path = path.clone();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.poll_chats_with(
                    &mut |_, since, resend| Link::start(path.clone(), since, resend),
                    window,
                    cx,
                );
            });
            full_draw(window, cx).clear(cx);
        });
    };

    // 1. Attach Host A chat.
    poll_with_record(cx);
    let (mut stream_a, _) = program.accept();
    send(&mut stream_a, &welcome());
    send(
        &mut stream_a,
        &snapshot(cursor(10, 3), vec![agent(1, "From Host A")]),
    );
    wait_until(|| {
        poll_with_record(cx);
        view.read_with(cx, |v, _| {
            v.chats.pane("w1:p1").is_some_and(|p| p.attached())
        })
    });

    // 2. Switch to Host B: Host A chat must rest (NOT drop) while Host B attaches.
    view.update(cx, |view, _| {
        view.selected_endpoint = 1;
        view.live = view.endpoints[1].live.clone();
    });
    poll_with_record(cx);
    assert!(view.read_with(cx, |v, _| v.chats.resting_target(&host_a_target)));
    let (mut stream_b, _) = program.accept();
    send(&mut stream_b, &welcome());
    send(
        &mut stream_b,
        &snapshot(cursor(20, 1), vec![agent(1, "From Host B")]),
    );
    wait_until(|| {
        poll_with_record(cx);
        view.read_with(cx, |v, _| {
            v.chats
                .pane("w1:p1")
                .is_some_and(|p| p.target == host_b_target && p.attached())
        })
    });
    assert!(view.read_with(cx, |v, _| v.chats.resting_target(&host_a_target)));

    // 3. Switch back to Host A: revives immediately with cached transcript + "Syncing…" header
    //    and reconnects with `since: Some(cursor(10, 3))`!
    view.update(cx, |view, _| {
        view.selected_endpoint = 0;
        view.live = view.endpoints[0].live.clone();
    });
    poll_with_record(cx);
    assert!(view.read_with(cx, |v, _| v.chats.resting_target(&host_b_target)));
    assert!(view.read_with(cx, |v, _| {
        let pane = v.chats.pane("w1:p1").unwrap();
        pane.target == host_a_target && pane.available() && pane.syncing()
    }));
    assert!(cx.debug_bounds("chat-view").is_some());
    assert!(cx.debug_bounds("chat-syncing").is_some());
    assert!(cx.debug_bounds("chat-reconnecting").is_none());

    let (mut stream_a2, greeting) = program.accept();
    assert_eq!(greeting, hello(Some(cursor(10, 3))));

    // Welcome brings it live and clears the Syncing indicator.
    send(&mut stream_a2, &welcome());
    wait_until(|| {
        poll_with_record(cx);
        view.read_with(cx, |v, _| {
            v.chats.pane("w1:p1").is_some_and(|p| p.attached())
        })
    });
    assert!(cx.debug_bounds("chat-syncing").is_none());

    // 4. Disconnecting Host B cleans up Host B's resting chat.
    view.update(cx, |view, _| {
        view.endpoints[1].live.status = ConnectionStatus::Disconnected;
    });
    poll_with_record(cx);
    assert!(!view.read_with(cx, |v, _| v.chats.resting_target(&host_b_target)));
}

#[gpui::test]
fn prewarm_selects_only_online_ssh_endpoints_with_acp_chats(cx: &mut TestAppContext) {
    let (view, _peer, cx) = overlay::open(cx, ConnectTarget::Local);
    view.update(cx, |view, _| {
        view.endpoints.push(make_endpoint(
            "ssh:online-acp",
            "penso@alpha",
            "w1:p1",
            Some(EP_A),
            true,
        ));
        view.endpoints.push(make_endpoint(
            "ssh:online-no-acp",
            "penso@beta",
            "w1:p1",
            None,
            true,
        ));
        view.endpoints.push(make_endpoint(
            "ssh:offline-acp",
            "penso@gamma",
            "w1:p1",
            Some(EP_B),
            false,
        ));
    });
    let mut warmed = Vec::new();
    view.read_with(cx, |view, _| {
        view.prewarm_chat_multiplexers_with(|host| {
            warmed.push(host.to_owned());
            true
        });
    });
    assert_eq!(warmed, ["penso@alpha"]);

    // Disabled feature warms nothing.
    view.update(cx, |view, _| {
        view.config.features.acp_chats = false;
    });
    warmed.clear();
    view.read_with(cx, |view, _| {
        view.prewarm_chat_multiplexers_with(|host| {
            warmed.push(host.to_owned());
            true
        });
    });
    assert!(warmed.is_empty());
}

#[gpui::test]
fn cold_remote_acp_pane_shows_loading_overlay_and_use_terminal_works(cx: &mut TestAppContext) {
    let (view, _peer, cx) = overlay::open(
        cx,
        ConnectTarget::Ssh {
            target: "penso@studio".into(),
            session: "default".into(),
        },
    );
    cx.simulate_resize(size(px(1100.), px(900.)));
    let program = Program::new();
    overlay::poll(&view, &program, cx);
    let (mut stream, _) = program.accept();
    overlay::poll(&view, &program, cx);

    // Cold remote herdr-acp pane shows the loading overlay immediately.
    assert!(cx.debug_bounds("chat-loading").is_some());
    assert!(cx.debug_bounds("chat-view").is_none());

    // Clicking "Use terminal" dismisses loading and marks pane raw.
    let button = cx.debug_bounds("chat-loading-terminal").unwrap();
    cx.simulate_click(button.center(), Modifiers::default());
    overlay::poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-loading").is_none());
    assert!(view.read_with(cx, |v, _| v.chats.raw("w1:p1")));

    // Turning raw off while still unsynced shows loading again until snapshot arrives.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_chat_raw("w1:p1", false, window, cx);
        });
    });
    overlay::poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-loading").is_some());

    send(&mut stream, &welcome());
    send(
        &mut stream,
        &snapshot(cursor(1, 0), vec![agent(1, "Remote ready")]),
    );
    wait_until(|| {
        overlay::poll(&view, &program, cx);
        cx.debug_bounds("chat-view").is_some()
    });
    assert!(cx.debug_bounds("chat-loading").is_none());
}

#[gpui::test]
fn cold_remote_herdr2_core_pane_shows_loading_overlay_until_snapshot(cx: &mut TestAppContext) {
    let target = ConnectTarget::Ssh {
        target: "penso@studio".into(),
        session: "default".into(),
    };
    let (view, _peer, cx) = overlay::open(cx, target.clone());
    cx.simulate_resize(size(px(1100.), px(900.)));
    let program = Program::new();
    let t1 = TerminalId::new("t1").unwrap();
    let info = TerminalInfo {
        agent: sheprd_client::protocol::AgentStatus::Unknown,
        cwd: None,
        foreground: Some(sheprd_backend::Process {
            name: "sheprd-acp".into(),
            pid: 42,
            argv: vec!["sheprd-acp".into()],
        }),
        id: t1.clone(),
        labels: BTreeMap::from([(TOKEN.to_owned(), EP_B.to_owned())]),
        name: None,
        reporter: None,
        state: RunState::Running,
        title: None,
    };
    view.update(cx, |view, _| {
        let snap = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        snap.agents[0].tokens.clear();
        view.live.status = ConnectionStatus::Disconnected;
        let tab = TabId::test(1);
        view.core_terminals
            .show_for_test(tab, Panes::single(t1.clone()), false, vec![info]);
        let scope = crate::browser::scope(&view.endpoints[view.selected_endpoint]);
        view.core_terminals.rehost_for_test(tab, scope, target);
    });
    // Render the core pane body directly in the window by polling and checking core_pane_body state.
    overlay::poll(&view, &program, cx);
    let (mut stream, _) = program.accept();
    overlay::poll(&view, &program, cx);

    let key = view.read_with(cx, |view, _| view.core_chat_key(TabId::test(1), &t1));
    assert!(view.read_with(cx, |view, _| {
        let pane = view.chats.pane(&key).unwrap();
        pane.loading() && !pane.available()
    }));

    send(&mut stream, &welcome());
    send(
        &mut stream,
        &snapshot(cursor(3, 0), vec![agent(1, "Core remote ready")]),
    );
    wait_until(|| {
        overlay::poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats
                .pane(&key)
                .is_some_and(|p| p.available() && !p.loading())
        })
    });
}

#[gpui::test]
fn disk_cache_hydrates_cold_remote_pane_immediately_and_dials_with_since(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("chat-cache");
    let target = remote_target("penso@studio", "w1:p1", EP_A);
    let cached_cursor = cursor(77, 4);
    let mut cached_transcript = Transcript::new("Claude");
    cached_transcript.status = Status::Idle;
    cached_transcript.entries = vec![agent(1, "Cached before restart")];

    // Pre-populate disk cache before opening the window (simulating app restart).
    Store::new(cache_root.clone(), Limits::default())
        .save(
            &Key::for_target(&target),
            &CachedTranscript {
                cursor: cached_cursor,
                transcript: cached_transcript,
                history_loaded: false,
            },
        )
        .unwrap();

    let (view, _peer, cx) = overlay::open(
        cx,
        ConnectTarget::Ssh {
            target: "penso@studio".into(),
            session: "default".into(),
        },
    );
    cx.update(|_, cx| {
        TranscriptCache::in_dir(cache_root, Limits::default()).install(cx);
    });

    let program = Program::new();
    // Poll 1: creates cold pane and dispatches async disk cache read (does not dial yet).
    overlay::poll(&view, &program, cx);
    // Wait for background disk read to complete and hydrate the pane.
    wait_until(|| {
        cx.run_until_parked();
        overlay::poll(&view, &program, cx);
        cx.debug_bounds("chat-view").is_some()
    });
    // Native chat renders immediately from disk cache with "Syncing…" header.
    assert!(cx.debug_bounds("chat-syncing").is_some());
    assert!(cx.debug_bounds("chat-loading").is_none());

    // Live link connects with `since: Some(cached_cursor)`!
    let (mut stream, greeting) = program.accept();
    assert_eq!(greeting, hello(Some(cached_cursor)));

    // Incremental change arrives without needing a full snapshot.
    send(&mut stream, &welcome());
    send(
        &mut stream,
        &change(append(1, " + live delta"), cursor(77, 5)),
    );
    wait_until(|| {
        overlay::poll(&view, &program, cx);
        view.read_with(cx, |v, _| {
            v.chats.pane("w1:p1").is_some_and(|p| {
                p.attached()
                    && p.session
                        .transcript()
                        .entries
                        .first()
                        .and_then(|e| e.kind.text())
                        == Some("Cached before restart + live delta")
            })
        })
    });
    assert!(cx.debug_bounds("chat-syncing").is_none());
}

#[test]
fn cached_history_loaded_survives_live_truncate_and_same_epoch_snapshot() {
    let mut session = Session::default();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "older-1"), agent(2, "older-2"), agent(3, "live-3")];
    session.seed_cached(cursor(50, 3), transcript, true);
    assert!(session.history_loaded());

    // Live connection greets and sends a Truncate past entry 3: paged older entries stay.
    session.begin();
    session.receive(welcome()).unwrap();
    session
        .receive(change(
            Change::Truncate { before: EntryId(3) },
            cursor(50, 4),
        ))
        .unwrap();
    let ids: Vec<EntryId> = session
        .transcript()
        .entries
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids, [EntryId(1), EntryId(2), EntryId(3)]);

    // A same-epoch snapshot starting at EntryId(3) also preserves the paged prefix.
    session
        .receive(snapshot(
            cursor(50, 5),
            vec![agent(3, "live-3"), agent(4, "live-4")],
        ))
        .unwrap();
    let ids: Vec<EntryId> = session
        .transcript()
        .entries
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids, [EntryId(1), EntryId(2), EntryId(3), EntryId(4)]);
}

#[gpui::test]
fn use_terminal_on_loading_acp_pane_focuses_inactive_split(cx: &mut TestAppContext) {
    let (view, mut peer, cx) = overlay::open(
        cx,
        ConnectTarget::Ssh {
            target: "penso@studio".into(),
            session: "default".into(),
        },
    );
    view.update(cx, |view, _| {
        // Focus is on another pane while `w1:p1` is an inactive split on screen.
        Arc::make_mut(view.live.snapshot.as_mut().unwrap()).focused_pane_id =
            Some("w1:other".into());
    });
    let program = Program::new();
    overlay::poll(&view, &program, cx);
    let (_stream, _) = program.accept();
    // Input waits for the daemon's frame to match the window.
    selection::acknowledge_size(&view, cx);
    overlay::poll(&view, &program, cx);

    let button = cx.debug_bounds("chat-loading-terminal").unwrap();
    cx.simulate_click(button.center(), Modifiers::default());
    overlay::poll(&view, &program, cx);

    assert!(view.read_with(cx, |view, _| view.chats.raw("w1:p1")));
    assert!(cx.update(|window, cx| view.read(cx).focus.is_focused(window)));
    // Clicking "Use terminal" in an inactive split sends a pane.focus request for `w1:p1`.
    let focus = std::iter::repeat_with(|| peer.request())
        .take(8)
        .find(|request| request["method"] == sheprd_client::Method::PaneFocus.as_str())
        .expect("a pane focus request");
    assert_eq!(focus["params"]["pane_id"], "w1:p1");
}

#[test]
fn an_empty_local_cache_waits_for_the_live_transcript() {
    let mut chats = Chats::default();
    chats.set_cache_enabled(true);
    let target = local_target("local", EP_A);
    chats.reconcile(
        vec![target.clone()],
        Instant::now(),
        &mut |_, _, _| unreachable!(),
    );
    let cached = CachedTranscript {
        cursor: cursor(1, 0),
        transcript: Transcript::new("Claude"),
        history_loaded: false,
    };
    assert!(!chats.finish_cache_lookup(&target, Some(cached), true));
    let pane = chats.pane("local").unwrap();
    assert!(!pane.available());
    assert!(pane.session.since().is_none());
}

/// A route switch while the disk cache is read moves the chat; the read still
/// lands on it, or it would never dial.
#[test]
fn a_cache_read_lands_on_a_chat_that_changed_route_meanwhile() {
    let mut chats = Chats::default();
    chats.set_cache_enabled(true);
    let target = remote_target("penso@studio", "w1:p1", EP_A);
    chats.reconcile(
        vec![target.clone()],
        Instant::now(),
        &mut |_, _, _| unreachable!(),
    );
    assert_eq!(chats.take_cache_lookups(), std::slice::from_ref(&target));
    let to = Route::Ssh("penso@studio.local".into());
    chats.reroute(
        &target.route,
        &to,
        &crate::core_terminals::Host::Local,
        false,
    );
    let mut transcript = Transcript::new("Claude");
    transcript.entries = vec![agent(1, "Cached")];
    let cached = CachedTranscript {
        cursor: cursor(5, 2),
        transcript,
        history_loaded: false,
    };
    assert!(chats.finish_cache_lookup(&target, Some(cached), true));
    let pane = chats.pane("w1:p1").unwrap();
    assert_eq!(pane.target.route, to);
    assert!(!pane.cache_pending(), "it dials at the next poll");
    assert_eq!(pane.session.since(), Some(cursor(5, 2)));
}

/// Files that finish copying while their chat rests, its host reconnecting
/// on another route, still reach it, and it can send again once back.
#[test]
fn files_finishing_while_a_rerouted_chat_rests_reach_it() {
    let mut chats = Chats::default();
    chats.set_cache_enabled(true);
    let target = remote_target("penso@studio", "w1:p1", EP_A);
    chats.reconcile(
        vec![target.clone()],
        Instant::now(),
        &mut |_, _, _| unreachable!(),
    );
    chats.take_cache_lookups();
    let mut transcript = Transcript::new("Claude");
    transcript.entries = vec![agent(1, "Cached")];
    let cached = CachedTranscript {
        cursor: cursor(5, 2),
        transcript,
        history_loaded: false,
    };
    assert!(chats.finish_cache_lookup(&target, Some(cached), true));
    chats.pane_mut("w1:p1").unwrap().uploading = 1;
    let to = Route::Ssh("penso@studio.local".into());
    chats.reroute(
        &target.route,
        &to,
        &crate::core_terminals::Host::Local,
        false,
    );
    let moved = Target {
        route: to,
        ..target.clone()
    };
    // The host lists no chats while it reconnects: this one rests.
    chats.reconcile_within(
        Vec::new(),
        std::slice::from_ref(&moved),
        Instant::now(),
        &mut |_, _, _| unreachable!(),
    );
    assert!(chats.has_resting("w1:p1"));

    // The copy that started before the switch comes back now.
    let pane = chats.chat_mut(&target).expect("the resting chat");
    pane.uploading -= 1;
    pane.take_files(vec!["/remote/upload.txt".into()]);

    // Back, it attaches again; nothing answers here, which is fine.
    chats.reconcile(vec![moved.clone()], Instant::now(), &mut |_, _, _| {
        Err(Error::Closed)
    });
    let pane = chats.pane("w1:p1").unwrap();
    assert_eq!(pane.target, moved);
    assert_eq!(pane.uploading, 0, "it can send again");
    assert_eq!(pane.attachments, [PathBuf::from("/remote/upload.txt")]);
}
