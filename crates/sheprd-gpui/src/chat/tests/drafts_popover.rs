//! The composer's drafts icon, count badge, and popover: lists unsent drafts
//! across all chats, filters by text/worktree/agent, automatically switches
//! to another draft's worktree and pane when clicked, recovers closed drafts,
//! and discards unwanted drafts cleanly.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::chat::{
    core_pane,
    drafts::{DraftMeta, Drafts, Place, navigate::merge_recovered},
    view::draft_badge_label,
};
use crate::core_terminals::Host;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use sheprd_backend::TerminalId;
use sheprd_client::{ConnectTarget, protocol::ClientShellPane};
use std::sync::Arc;

fn idle() -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Hi.")];
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

fn composer_text(view: &gpui::Entity<crate::SheprdWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |view, cx| {
        let pane = view.chats.panes().next().unwrap();
        pane.composer.as_ref().unwrap().read(cx).text().to_owned()
    })
}

#[test]
fn core_pane_parse_key_round_trips_local_and_remote_hosts() {
    let terminal = TerminalId::new("t42").unwrap();
    let local_key = core_pane::key_on(&Host::Local, &terminal);
    assert_eq!(
        core_pane::parse_key(&local_key),
        Some((Host::Local, terminal.clone()))
    );

    let remote_host = Host::Remote(crate::browser::Scope::endpoint("ssh:box:prod"));
    let remote_key = core_pane::key_on(&remote_host, &terminal);
    assert_eq!(
        core_pane::parse_key(&remote_key),
        Some((remote_host, terminal))
    );
    assert_eq!(core_pane::parse_key("not-a-core-key"), None);
}

#[test]
fn badge_label_and_recovered_merge_handle_edge_cases() {
    assert_eq!(draft_badge_label(1), "1");
    assert_eq!(draft_badge_label(99), "99");
    assert_eq!(draft_badge_label(100), "99+");

    assert_eq!(merge_recovered("", "old thought"), "old thought");
    assert_eq!(merge_recovered("   ", "old thought"), "old thought");
    assert_eq!(
        merge_recovered("current", "old thought"),
        "current\n\nold thought"
    );
}

#[gpui::test]
fn drafts_badge_counts_drafts_and_selecting_another_worktree_navigates_to_it(
    cx: &mut TestAppContext,
) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);

    // Button is visible in the composer, with no badge while there are no drafts.
    assert!(cx.debug_bounds("chat-drafts").is_some());
    assert!(cx.debug_bounds("chat-drafts-badge").is_none());

    // Add a second worktree and agent pane to the live snapshot.
    let endpoint_id = view.read_with(cx, |view, _| {
        view.endpoints[view.selected_endpoint].id.clone()
    });
    view.update(cx, |view, _| {
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        let mut ws2 = snapshot.workspaces[0].clone();
        ws2.workspace_id = "w2".into();
        ws2.label = "feature-auth".into();
        ws2.focused = false;
        snapshot.workspaces.push(ws2);
        snapshot.panes.push(ClientShellPane {
            pane_id: "p2".into(),
            workspace_id: "w2".into(),
            tab_id: "t2".into(),
            label: None,
            cwd: None,
            foreground_cwd: None,
            focused: false,
            right_click_passthrough: false,
        });
        let mut agent2 = snapshot.agents[0].clone();
        agent2.pane_id = "p2".into();
        agent2.workspace_id = "w2".into();
        agent2.tab_id = "t2".into();
        agent2.agent = Some("codex".into());
        agent2.focused = false;
        snapshot.agents.push(agent2);
    });

    // Save an unsent draft in the other worktree's pane, plus type one in the current chat.
    let other_place = Place::Herdr {
        endpoint: endpoint_id.clone(),
        pane: "p2".into(),
    };
    cx.update(|_, cx| {
        Drafts::record_with_meta(
            cx,
            &other_place,
            "chat-other",
            "finish oauth callback tests",
            None,
            DraftMeta {
                agent: Some("Codex".into()),
                workspace: Some("feature-auth".into()),
                updated_ms: Some(1_000),
            },
        );
    });
    cx.simulate_input("current chat draft");
    poll(&view, &program, cx);

    // Badge appears and reflects both drafts; it stays visible in expanded long-form too.
    assert!(cx.debug_bounds("chat-drafts-badge").is_some());
    view.read_with(cx, |view, _| {
        assert_eq!(view.chat_drafts.len(), 2);
    });

    click("chat-long-form", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-drafts").is_some());
    assert!(cx.debug_bounds("chat-drafts-badge").is_some());
    click("chat-long-form", cx);
    poll(&view, &program, cx);

    // Open the drafts popover: the other worktree's draft is listed first.
    click("chat-drafts", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-drafts-popover").is_some());
    assert!(cx.debug_bounds("chat-draft-0").is_some());
    assert!(cx.debug_bounds("chat-draft-1").is_some());

    let ordered = view.read_with(cx, |view, cx| {
        let pane_id = view.chats.panes().next().unwrap().target.pane_id.clone();
        view.chat_draft_items(&pane_id, cx)
    });
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].place, other_place);
    assert!(!ordered[0].current);
    assert_eq!(ordered[0].workspace.as_deref(), Some("feature-auth"));
    assert!(ordered[1].current);

    // Clicking the other worktree's draft closes the popover and navigates to its pane/worktree.
    click("chat-draft-0", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-drafts-popover").is_none());
    let navigated = view.read_with(cx, |view, _| {
        view.pending_navigation.clone().or_else(|| {
            view.live
                .activation
                .as_ref()
                .and_then(|activation| activation.focus.clone())
        })
    });
    assert_eq!(navigated, Some(crate::NavigationTarget::Pane("p2".into())));
}

#[gpui::test]
fn closed_draft_recovers_into_composer_and_discard_removes_it(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);

    let endpoint_id = view.read_with(cx, |view, _| {
        view.endpoints[view.selected_endpoint].id.clone()
    });
    let closed_a = Place::Herdr {
        endpoint: endpoint_id.clone(),
        pane: "gone-pane-1".into(),
    };
    let closed_b = Place::Herdr {
        endpoint: endpoint_id,
        pane: "gone-pane-2".into(),
    };
    cx.update(|_, cx| {
        Drafts::record_with_meta(
            cx,
            &closed_a,
            "chat-old-1",
            "discard me please",
            None,
            DraftMeta {
                agent: Some("Claude".into()),
                workspace: Some("old-branch".into()),
                updated_ms: Some(1_000),
            },
        );
        Drafts::record_with_meta(
            cx,
            &closed_b,
            "chat-old-2",
            "recover this thought",
            None,
            DraftMeta {
                agent: Some("Codex".into()),
                workspace: Some("archived-wt".into()),
                updated_ms: Some(2_000),
            },
        );
    });
    poll(&view, &program, cx);
    assert_eq!(view.read_with(cx, |view, _| view.chat_drafts.len()), 2);

    // Open popover: most recent (closed_b) is index 0, older (closed_a) is index 1.
    click("chat-drafts", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-drafts-popover").is_some());

    // Discard index 1 (closed_a): popover stays usable and count drops to 1.
    click("chat-draft-discard-1", cx);
    poll(&view, &program, cx);
    assert_eq!(view.read_with(cx, |view, _| view.chat_drafts.len()), 1);
    assert!(cx.debug_bounds("chat-draft-1").is_none());

    // Click index 0 (closed_b): its text is recovered into the current composer and the
    // orphaned closed draft is removed.
    click("chat-draft-0", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-drafts-popover").is_none());
    assert_eq!(composer_text(&view, cx), "recover this thought");
    // Only the current chat's draft remains (the orphaned `gone-pane-2` entry is gone).
    view.read_with(cx, |view, _| {
        assert!(!view.chat_drafts.contains(&closed_b));
        assert_eq!(view.chat_drafts.len(), 1);
    });
}

#[gpui::test]
fn recovering_and_discarding_drafts_during_sign_in_use_the_held_message(cx: &mut TestAppContext) {
    use sheprd_chat_protocol::{AuthMethodKind, AuthOption, AuthPrompt, AuthState};

    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);

    // Type an initial draft before sign-in asks for an API key.
    cx.simulate_input("held draft");
    poll(&view, &program, cx);
    let (pane_id, current_place) = view.read_with(cx, |view, _| {
        let pane_id = view.chats.panes().next().unwrap().target.pane_id.clone();
        let endpoint = view.endpoints[view.selected_endpoint].id.clone();
        (
            pane_id.clone(),
            Place::Herdr {
                endpoint,
                pane: pane_id,
            },
        )
    });

    // Enter sign-in asking for a code: `"held draft"` is set aside in `sign_in.held()`.
    let mut auth_transcript = Transcript::new("Claude");
    auth_transcript.status = Status::Idle;
    auth_transcript.entries = vec![agent(1, "Hi.")];
    auth_transcript.auth = Some(AuthPrompt {
        agent: "codex".into(),
        agent_name: "Codex".into(),
        methods: vec![AuthOption {
            id: "api_key".into(),
            name: "Use API Key".into(),
            description: None,
            kind: AuthMethodKind::ApiKey,
        }],
        state: AuthState::InProgress {
            method_id: "api_key".into(),
            url: None,
            user_code: None,
            instructions: "Paste your API key".into(),
            expects_code: true,
            code_label: Some("API key".into()),
        },
    });
    send(
        &mut stream,
        &ServerMessage::Snapshot {
            cursor: cursor(1, 1),
            transcript: Box::new(auth_transcript),
        },
    );
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane(&pane_id).unwrap().sign_in.held() == "held draft"
        })
    });

    // User types a secret code into the auth code field.
    cx.simulate_input("sk-secret");
    poll(&view, &program, cx);
    assert_eq!(composer_text(&view, cx), "sk-secret");

    // Seed a closed draft and recover it while sign-in is active.
    let closed_place = Place::Herdr {
        endpoint: view.read_with(cx, |view, _| {
            view.endpoints[view.selected_endpoint].id.clone()
        }),
        pane: "gone-pane-signin".into(),
    };
    cx.update(|_, cx| {
        Drafts::record_with_meta(
            cx,
            &closed_place,
            "chat-old-signin",
            "recovered thought",
            None,
            DraftMeta::default(),
        );
    });
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_chat_draft(&pane_id, &closed_place, window, cx);
        });
    });
    poll(&view, &program, cx);

    // Code field is untouched; held message received the recovered text; closed draft removed.
    assert_eq!(composer_text(&view, cx), "sk-secret");
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.chats.pane(&pane_id).unwrap().sign_in.held(),
            "held draft\n\nrecovered thought"
        );
        assert!(!view.chat_drafts.contains(&closed_place));
    });

    // Discarding the current chat's draft clears the held message, not the auth code.
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.discard_chat_draft(&current_place, cx);
        });
    });
    poll(&view, &program, cx);
    assert_eq!(composer_text(&view, cx), "sk-secret");
    view.read_with(cx, |view, _| {
        assert_eq!(view.chats.pane(&pane_id).unwrap().sign_in.held(), "");
        assert!(!view.chat_drafts.contains(&current_place));
    });

    // Ending sign-in must not bring back the discarded draft.
    let mut done_transcript = Transcript::new("Claude");
    done_transcript.status = Status::Idle;
    done_transcript.entries = vec![agent(1, "Hi.")];
    send(
        &mut stream,
        &ServerMessage::Snapshot {
            cursor: cursor(1, 2),
            transcript: Box::new(done_transcript),
        },
    );
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats
                .pane(&pane_id)
                .unwrap()
                .session
                .transcript()
                .auth
                .is_none()
        })
    });
    assert_eq!(composer_text(&view, cx), "");
    view.read_with(cx, |view, _| {
        assert!(!view.chat_drafts.contains(&current_place));
    });
}

#[gpui::test]
fn recovering_a_closed_draft_past_the_size_limit_keeps_the_source_draft(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);

    let pane_id = view.read_with(cx, |view, _| {
        view.chats.panes().next().unwrap().target.pane_id.clone()
    });
    let endpoint_id = view.read_with(cx, |view, _| {
        view.endpoints[view.selected_endpoint].id.clone()
    });
    let big_existing = "a".repeat(20 * 1024);
    let big_closed = "b".repeat(20 * 1024);
    cx.update(|_, cx| {
        let input = view
            .read(cx)
            .chats
            .pane(&pane_id)
            .unwrap()
            .composer
            .clone()
            .unwrap();
        input.update(cx, |input, cx| {
            input.set_text_at(&big_existing, big_existing.len(), cx);
        });
    });
    let closed_place = Place::Herdr {
        endpoint: endpoint_id,
        pane: "gone-pane-large".into(),
    };
    cx.update(|_, cx| {
        Drafts::record_with_meta(
            cx,
            &closed_place,
            "chat-old-large",
            &big_closed,
            None,
            DraftMeta::default(),
        );
    });
    poll(&view, &program, cx);

    // Recovering combines into >32 KiB: composer gets all 40 KiB, and the source
    // draft stays in Drafts because the destination store truncates past 32 KiB.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_chat_draft(&pane_id, &closed_place, window, cx);
        });
    });
    poll(&view, &program, cx);

    let combined = composer_text(&view, cx);
    assert_eq!(combined.len(), big_existing.len() + 2 + big_closed.len());
    view.read_with(cx, |view, _| {
        assert!(
            view.chat_drafts.contains(&closed_place),
            "source draft must remain when merged draft exceeds persisted byte limit"
        );
    });
}

#[gpui::test]
fn recovering_at_max_drafts_does_not_evict_an_unrelated_draft(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);

    let pane_id = view.read_with(cx, |view, _| {
        view.chats.panes().next().unwrap().target.pane_id.clone()
    });
    let endpoint_id = view.read_with(cx, |view, _| {
        view.endpoints[view.selected_endpoint].id.clone()
    });

    // Fill all MAX_DRAFTS (64) slots with closed drafts; slot 0 is oldest, slot 30 is recovered.
    let mut places = Vec::new();
    cx.update(|_, cx| {
        for index in 0..crate::chat::drafts::MAX_DRAFTS {
            let place = Place::Herdr {
                endpoint: endpoint_id.clone(),
                pane: format!("closed-pane-{index}"),
            };
            Drafts::record_with_meta(
                cx,
                &place,
                &format!("chat-{index}"),
                &format!("draft number {index}"),
                None,
                DraftMeta::default(),
            );
            places.push(place);
        }
    });
    poll(&view, &program, cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.chat_drafts.len()),
        crate::chat::drafts::MAX_DRAFTS
    );

    let oldest = places[0].clone();
    let chosen = places[30].clone();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_chat_draft(&pane_id, &chosen, window, cx);
        });
    });
    poll(&view, &program, cx);

    assert_eq!(composer_text(&view, cx), "draft number 30");
    view.read_with(cx, |view, _| {
        assert_eq!(view.chat_drafts.len(), crate::chat::drafts::MAX_DRAFTS);
        assert!(
            view.chat_drafts.contains(&oldest),
            "oldest unrelated draft must not be evicted"
        );
        assert!(
            !view.chat_drafts.contains(&chosen),
            "recovered source slot should be freed"
        );
    });
}
