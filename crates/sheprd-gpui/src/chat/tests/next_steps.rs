use crate::chat::next_steps::{Chip, asks, chips, offer, steps};
use sheprd_chat_protocol::{Entry, EntryId, EntryKind, Status, Transcript};
use sheprd_remote_control::control::shortcuts::{TextShortcut, TextShortcuts};

fn agent(id: u64, text: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Agent { text: text.into() },
    }
}

fn idle(entries: Vec<Entry>) -> Transcript {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = entries;
    transcript
}

#[test]
fn a_reply_offers_up_to_three_suggestions_main_first() {
    assert_eq!(steps("Done.\n::next Commit"), ["Commit"]);
    assert_eq!(
        steps("Done.\n::next Commit\n::next Run it\n::next Port it\n::next Ship"),
        ["Commit", "Run it", "Port it"]
    );
    assert_eq!(steps("```\n::next Commit\n```\n::next Run it"), ["Run it"]);
    assert!(steps("Nothing to suggest.").is_empty());
    // A fence opened beside a bubble's effect name holds code too.
    assert_eq!(
        steps(":::slam ```text\n::next Example\n```\n:::\n::next Commit"),
        ["Commit"]
    );
}

#[test]
fn only_the_last_reply_of_a_finished_turn_offers_them() {
    let reply = agent(2, "Done.\n::next Commit\n::next Run it");
    let offered = offer(&idle(vec![reply.clone()]), None).expect("offered");
    assert_eq!((offered.entry, offered.steps.len()), (EntryId(2), 2));
    assert!(!offered.continues);
    // Dismissed, or answered since, it offers nothing.
    assert_eq!(offer(&idle(vec![reply.clone()]), Some(EntryId(2))), None);
    let answered = Entry {
        id: EntryId(3),
        kind: EntryKind::User {
            text: "commit".into(),
            files: 0,
            note: None,
            guest: None,
        },
    };
    assert_eq!(offer(&idle(vec![reply.clone(), answered]), None), None);
    // Nor while the agent works.
    let mut working = idle(vec![reply]);
    working.status = Status::Working;
    assert_eq!(offer(&working, None), None);
}

fn ship() -> TextShortcuts {
    TextShortcuts::new(
        [TextShortcut {
            id: "ship".into(),
            title: "Ship it".into(),
            text: "Commit, push, and open a PR".into(),
            uses: 0,
            pinned: false,
        }],
        1,
    )
}

#[test]
fn a_suggested_shortcut_shows_its_title_and_sends_its_text() {
    let steps = steps("Done.\n::next shortcut:ship\n::next Run it\n::next shortcut:gone");
    assert_eq!(
        chips(steps, &ship()),
        [
            Chip {
                label: "Ship it".into(),
                text: "Commit, push, and open a PR".into(),
                shortcut: Some("ship".into()),
            },
            Chip {
                label: "Run it".into(),
                text: "Run it".into(),
                shortcut: None,
            },
        ]
    );
}

fn handed_over(id: u64, kept: usize) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Handoff(sheprd_chat_protocol::HandedOver {
            from: Some(sheprd_chat_protocol::Agent::Codex),
            kept,
            omitted: 0,
            resumed: false,
            to: sheprd_chat_protocol::Agent::Claude,
        }),
    }
}

#[test]
fn an_agent_that_took_over_offers_to_continue_until_prompted() {
    let reply = agent(1, "Working on it.\n::next Commit");
    let switched = Entry {
        id: EntryId(3),
        kind: EntryKind::Notice {
            answers: Vec::new(),
            details: None,
            level: sheprd_chat_protocol::NoticeLevel::Info,
            text: "Switched to Claude.".into(),
        },
    };
    let entries = vec![reply.clone(), handed_over(2, 2), switched];
    let offered = offer(&idle(entries.clone()), None).expect("offered");
    assert_eq!(offered.entry, EntryId(2));
    assert_eq!(offered.steps, ["Continue where you left off"]);
    assert!(offered.continues);
    // Dismissed, it offers nothing, not even the earlier reply's.
    assert_eq!(offer(&idle(entries.clone()), Some(EntryId(2))), None);
    // Prompted since, the conversation went with that prompt.
    let mut prompted = entries;
    prompted.push(Entry {
        id: EntryId(4),
        kind: EntryKind::User {
            text: "proceed".into(),
            files: 0,
            note: None,
            guest: None,
        },
    });
    assert_eq!(offer(&idle(prompted), None), None);
    // With nothing handed over, there is nothing to continue.
    assert_eq!(
        offer(&idle(vec![reply.clone(), handed_over(2, 0)]), None),
        None
    );
    // Switched back to Codex before prompting Claude: Claude's handoff is
    // not Codex's to continue.
    let mut back = idle(vec![reply, handed_over(2, 2)]);
    back.agent = "Codex".into();
    assert_eq!(offer(&back, None), None);
}

fn turn(id: u64, end: sheprd_chat_protocol::TurnEnd) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Turn(sheprd_chat_protocol::TurnSummary {
            patch: None,
            duration_ms: 2_000,
            ended_ms: None,
            end,
            tokens: None,
        }),
    }
}

#[test]
fn a_stopped_turn_offers_to_continue_in_case_it_was_a_stray_click() {
    use sheprd_chat_protocol::TurnEnd;
    let reply = agent(1, "Reading the code.\n::next Commit");
    let stopped = vec![reply.clone(), turn(2, TurnEnd::Cancelled)];
    let offered = offer(&idle(stopped.clone()), None).expect("offered");
    assert_eq!(offered.entry, EntryId(2));
    assert_eq!(offered.steps, ["Continue where you left off"]);
    assert!(offered.continues);
    assert_eq!(offer(&idle(stopped), Some(EntryId(2))), None);
    // A turn that ended by itself offers its reply's suggestions instead.
    let done = offer(&idle(vec![reply, turn(2, TurnEnd::Done)]), None).expect("offered");
    assert_eq!(
        (done.entry, done.steps),
        (EntryId(1), vec!["Commit".to_owned()])
    );
}

mod window {
    use crate::chat::tests::{
        next_steps::{TextShortcut, handed_over, ship},
        overlay::{attach_with, open, poll},
        *,
    };
    use gpui::{Modifiers, TestAppContext};
    use sheprd_chat_protocol::Command;
    use sheprd_client::ConnectTarget;

    fn offered() -> ServerMessage {
        let mut transcript = Transcript::new("Claude");
        transcript.status = Status::Idle;
        transcript.entries = vec![agent(1, "Done.\n::next Commit\n::next Run it")];
        ServerMessage::Snapshot {
            cursor: cursor(1, 0),
            transcript: Box::new(transcript),
        }
    }

    #[gpui::test]
    fn live_recommendations_refresh_while_the_transcript_is_unchanged(cx: &mut TestAppContext) {
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        view.update(cx, |view, _| {
            let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
            snapshot.workspaces[0].worktree.as_mut().unwrap().key =
                crate::sidebar::layout_tests::REPO_KEY.into();
        });
        let program = Program::new();
        let _stream = attach_with(
            &view,
            &program,
            snapshot(cursor(1, 0), vec![agent(1, "Done.")]),
            cx,
        );
        let seed = |pr, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, cx| {
                view.seed_chat_own_pull_request("w1:p1", pr);
                cx.notify();
            });
            poll(&view, &program, cx);
        };
        assert!(cx.debug_bounds("chat-next-steps").is_none());
        seed(crate::pull_request::ci_fixture().unwrap(), cx);
        assert!(cx.debug_bounds("chat-next-0").is_some());
        let dismiss = cx.debug_bounds("chat-next-dismiss").unwrap();
        cx.simulate_click(dismiss.center(), Modifiers::default());
        seed(crate::pull_request::ci_fixture().unwrap(), cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
        let mut fresh = crate::pull_request::ci_fixture().unwrap();
        fresh.head_ref_oid = "f".repeat(40);
        seed(fresh, cx);
        assert!(cx.debug_bounds("chat-next-0").is_some());
        seed(crate::pull_request::green_fixture().unwrap(), cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
    }

    #[gpui::test]
    fn ssh_reported_pull_requests_use_host_facts_instead_of_badge_tone(cx: &mut TestAppContext) {
        use crate::pull_request::{MergeState, ReviewDecision, State, Tone, ci_fixture};
        use crate::remote::host_pull_requests::HostPullRequests;
        use sheprd_remote_control::control::{
            pull_requests::{PullRequests, WorkspacePullRequest},
            recommendations::PrFacts,
        };

        let (view, _peer, cx) = open(
            cx,
            ConnectTarget::Ssh {
                target: "me@studio".into(),
                session: "default".into(),
            },
        );
        let (endpoint_id, boot_id, workspace_id, cwd, branch) = view.update(cx, |view, _| {
            let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
            let ws = &mut snapshot.workspaces[0];
            // SSH origins require a POSIX repository key even when tests run on Windows.
            ws.worktree.as_mut().unwrap().key = "/fixture/agent-launcher/.git".into();
            ws.branch = Some("fix-ci".into());
            (
                view.endpoints[0].id.clone(),
                snapshot.boot_id.clone(),
                ws.workspace_id.clone(),
                ws.new_workspace_cwd.clone(),
                "fix-ci".to_owned(),
            )
        });
        let program = Program::new();
        let _stream = attach_with(
            &view,
            &program,
            snapshot(cursor(1, 0), vec![agent(1, "Done.")]),
            cx,
        );
        let apply = |facts: Option<PrFacts>, cx: &mut gpui::VisualTestContext| -> Vec<String> {
            view.update(cx, |view, cx| {
                HostPullRequests::seed(
                    cx,
                    &endpoint_id,
                    PullRequests {
                        boot_id: boot_id.clone(),
                        entries: vec![WorkspacePullRequest {
                            workspace_id: workspace_id.clone(),
                            cwd: cwd.clone(),
                            branch: branch.clone(),
                            number: 42,
                            url: "https://github.com/acme/api/pull/42".into(),
                            tone: Tone::Attention,
                            title: "Fix checks".into(),
                            state: State::Open,
                            details: None,
                            facts,
                            head_oid: "0123456789abcdef0123456789abcdef01234567".into(),
                        }],
                        ..PullRequests::default()
                    },
                );
                assert!(view.apply_reported_pull_requests(cx));
                let chat = view.chats.pane("w1:p1").unwrap();
                view.chat_recommendations(chat, cx)
                    .hints
                    .into_iter()
                    .map(|hint| hint.label)
                    .collect()
            })
        };

        // Failed CI with no conflicts must suggest "Fix CI", never "Resolve conflicts".
        let ci_pr = ci_fixture().unwrap();
        assert_eq!(ci_pr.tone(), Tone::Attention);
        assert_eq!(apply(PrFacts::of(&ci_pr), cx), vec!["Fix CI"]);

        // Requested changes and behind-base status from the host survive too.
        let mut review_pr = crate::pull_request::green_fixture().unwrap();
        review_pr.review_decision = ReviewDecision::ChangesRequested;
        review_pr.merge_state_status = MergeState::Behind;
        review_pr.base_ref_name = "main".into();
        assert_eq!(
            apply(PrFacts::of(&review_pr), cx),
            vec!["Address review feedback", "Merge main"]
        );

        // An older host without `facts` must not infer conflicts from `Tone::Attention`.
        assert!(apply(None, cx).is_empty());
    }

    #[gpui::test]
    fn a_chip_sends_its_suggestion_once_and_goes_away(cx: &mut TestAppContext) {
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        let program = Program::new();
        let mut stream = attach_with(&view, &program, offered(), cx);
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-1").is_some());
        let chip = cx.debug_bounds("chat-next-1").unwrap();
        cx.simulate_click(
            chip.center(),
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        let draft = |cx: &gpui::VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.chats
                    .panes()
                    .next()
                    .unwrap()
                    .composer
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .text()
                    .to_owned()
            })
        };
        assert_eq!(draft(cx), "Run it");
        cx.simulate_keystrokes(crate::actions::HISTORY_KEYS[0]);
        assert_eq!(draft(cx), "");
        poll(&view, &program, cx);
        let chip = cx.debug_bounds("chat-next-1").unwrap();
        cx.simulate_click(chip.center(), Modifiers::default());
        match read(&mut stream) {
            Some(ClientMessage::Command {
                command: Command::Prompt { text, origin, .. },
                ..
            }) => {
                assert_eq!(text, "Run it");
                assert_eq!(origin, Some(TYPED_HERE));
            }
            other => panic!("a prompt, got {other:?}"),
        }
        // Gone before the prompt reaches the transcript: no second send.
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
    }

    #[gpui::test]
    fn holding_then_clicking_combines_suggestions_until_enter(cx: &mut TestAppContext) {
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        let program = Program::new();
        let mut stream = attach_with(&view, &program, offered(), cx);
        let run = cx.debug_bounds("chat-next-1").unwrap().center();
        cx.simulate_mouse_down(run, gpui::MouseButton::Left, Modifiers::default());
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.simulate_mouse_up(run, gpui::MouseButton::Left, Modifiers::default());
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-1").is_none());
        assert!(cx.debug_bounds("chat-next-all").is_none());
        let commit = cx.debug_bounds("chat-next-0").unwrap().center();
        cx.simulate_click(commit, Modifiers::default());
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
        cx.simulate_input(" please");
        cx.simulate_keystrokes("enter");
        match read(&mut stream) {
            Some(ClientMessage::Command {
                command: Command::Prompt { text, .. },
                ..
            }) => assert_eq!(text, "Run it\nCommit please"),
            other => panic!("expected the combined prompt, got {other:?}"),
        }
    }

    #[gpui::test]
    fn add_all_drafts_three_in_order_with_full_shortcut_text(cx: &mut TestAppContext) {
        cx.update(|cx| crate::text_shortcuts::Store::hold(cx, ship()));
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        let program = Program::new();
        let reply = agent(1, "::next Test 🦀\n::next Review\n::next shortcut:ship");
        let _stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![reply]), cx);
        let all = cx.debug_bounds("chat-next-all").unwrap().center();
        cx.simulate_click(all, Modifiers::default());
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
        view.read_with(cx, |view, cx| {
            let pane = view.chats.pane("w1:p1").unwrap();
            assert_eq!(
                pane.composer.as_ref().unwrap().read(cx).text(),
                "Test 🦀\nReview\nCommit, push, and open a PR"
            );
        });
    }

    #[gpui::test]
    fn alt_click_then_typing_hides_the_other_choices(cx: &mut TestAppContext) {
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        let program = Program::new();
        let _stream = attach_with(&view, &program, offered(), cx);
        let chip = cx.debug_bounds("chat-next-0").unwrap().center();
        cx.simulate_click(
            chip,
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-0").is_some());
        cx.simulate_input(" later");
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
        view.read_with(cx, |view, cx| {
            let pane = view.chats.pane("w1:p1").unwrap();
            assert_eq!(
                pane.composer.as_ref().unwrap().read(cx).text(),
                "Commit later"
            );
        });
    }

    #[gpui::test]
    fn typing_puts_the_continue_chip_away(cx: &mut TestAppContext) {
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        let program = Program::new();
        let mut transcript = Transcript::new("Claude");
        transcript.status = Status::Idle;
        transcript.entries = vec![handed_over(1, 2)];
        let snapshot = ServerMessage::Snapshot {
            cursor: cursor(1, 0),
            transcript: Box::new(transcript),
        };
        let _stream = attach_with(&view, &program, snapshot, cx);
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-0").is_some());
        assert!(cx.debug_bounds("chat-next-dismiss").is_none());
        cx.simulate_input("h");
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
    }

    #[gpui::test]
    fn no_chips_while_files_are_copying(cx: &mut TestAppContext) {
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        let program = Program::new();
        let _stream = attach_with(&view, &program, offered(), cx);
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-steps").is_some());
        view.update(cx, |view, cx| {
            view.chats.panes_mut().next().unwrap().uploading = 1;
            cx.notify();
        });
        poll(&view, &program, cx);
        assert!(cx.debug_bounds("chat-next-steps").is_none());
    }

    #[gpui::test]
    fn a_shortcut_chip_sends_its_text_and_counts_a_use(cx: &mut TestAppContext) {
        // Another shortcut used once leads until this click's use counts.
        let mut list = ship();
        list.shortcuts.insert(
            0,
            TextShortcut {
                id: "carry-on".into(),
                title: "Carry on".into(),
                text: "Please continue".into(),
                uses: 1,
                pinned: false,
            },
        );
        cx.update(|cx| crate::text_shortcuts::Store::hold(cx, list));
        let (view, _peer, cx) = open(cx, ConnectTarget::Local);
        let program = Program::new();
        let mut transcript = Transcript::new("Claude");
        transcript.status = Status::Idle;
        transcript.entries = vec![agent(1, "Done.\n::next shortcut:ship\n::next Ship it")];
        let mut stream = attach_with(
            &view,
            &program,
            ServerMessage::Snapshot {
                cursor: cursor(1, 0),
                transcript: Box::new(transcript),
            },
            cx,
        );
        poll(&view, &program, cx);
        let icon = cx
            .debug_bounds("chat-next-shortcut-0")
            .expect("shortcut icon");
        assert!(cx.debug_bounds("chat-next-1").is_some());
        assert!(cx.debug_bounds("chat-next-shortcut-1").is_none());
        cx.simulate_click(icon.center(), Modifiers::default());
        match read(&mut stream) {
            Some(ClientMessage::Command {
                command: Command::Prompt { text, origin, .. },
                ..
            }) => {
                assert_eq!(text, "Commit, push, and open a PR");
                let hints = origin.expect("an origin").shortcuts;
                let ids: Vec<&str> = hints.iter().map(|hint| hint.id.as_str()).collect();
                // The agent hears the order this use makes.
                assert_eq!(ids, ["ship", "carry-on"]);
                assert_eq!(hints[0].title, "Ship it");
            }
            other => panic!("a prompt, got {other:?}"),
        }
        let uses = cx.update(|_, cx| {
            let list = crate::text_shortcuts::Store::current(cx);
            list.shortcuts
                .iter()
                .find(|shortcut| shortcut.id == "ship")
                .map(|shortcut| shortcut.uses)
        });
        assert_eq!(uses, Some(1));
    }
}

#[test]
fn live_recommendations_follow_the_checkout_without_a_new_reply() {
    use crate::chat::next_steps::{current, with_history};
    use crate::pull_request::{MergeState, ReviewDecision, State, ci_fixture, green_fixture};
    use sheprd_remote_control::control::recommendations::{Checkout, PrFacts, RailFacts};

    let transcript = idle(vec![agent(1, "Done.")]);
    let shortcuts = TextShortcuts::new(
        [TextShortcut {
            id: "ci".into(),
            title: "Fix CI".into(),
            text: "Inspect the job, fix it".into(),
            uses: 0,
            pinned: false,
        }],
        1,
    );
    let mut pr = ci_fixture().unwrap();
    let mut checkout = Checkout {
        pr: PrFacts::of(&pr),
        ..Default::default()
    };
    let mut rail = RailFacts::default();
    let failed = checkout.suggest(&rail);
    let (_, chips) = current(&transcript, None, &[], &failed, &shortcuts).unwrap();
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].text, "Inspect the job, fix it");
    assert_eq!(
        with_history(&transcript, &shortcuts, &failed)[0].chip,
        chips[0]
    );
    let hidden = [failed.hints[0].key.clone()];
    assert!(current(&transcript, Some(EntryId(1)), &hidden, &failed, &shortcuts).is_none());
    pr.head_ref_oid = "a".repeat(40);
    pr.merge_state_status = MergeState::Dirty;
    checkout.pr = PrFacts::of(&pr);
    rail.tests = Some(42);
    let next = checkout.suggest(&rail);
    let (_, chips) = current(&transcript, Some(EntryId(1)), &hidden, &next, &shortcuts).unwrap();
    assert_eq!(
        chips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
        ["Resolve conflicts", "Fix CI", "Fix failing tests"]
    );

    let mut pr = green_fixture().unwrap();
    pr.review_decision = ReviewDecision::Approved;
    checkout.pr = PrFacts::of(&pr);
    let rev = checkout.pr.as_ref().unwrap().revision;
    rail.tests = None;
    rail.issues = Some((rev, 2, 9));
    assert_eq!(
        checkout.suggest(&rail).hints[0].label,
        "Address 2 review issues"
    );
    rail.issues = Some((rev.wrapping_add(1), 2, 9));
    let green = checkout.suggest(&rail);
    let reply = idle(vec![agent(
        1,
        "::next shortcut:ci\n::next A\n::next B\n::next C",
    )]);
    let (_, chips) = current(&reply, None, &[], &green, &shortcuts).unwrap();
    assert_eq!(
        chips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
        ["Merge PR #8", "A", "B"]
    );
    pr.state = State::Closed;
    checkout.pr = PrFacts::of(&pr);
    assert!(checkout.suggest(&rail).hints.is_empty());
}

#[test]
fn a_reply_ending_with_a_question_offers_yes() {
    assert!(asks(
        "Step 1 plus step 2 is a first PR.\n\nWant me to start on step 1 + 2?"
    ));
    assert!(asks("**Ship it?**\n\n::wizz"));
    assert!(!asks("Is that right? It is.\n"));
    assert!(!asks("Does this compile?\n```rust\nfn main() {}\n```"));
    assert!(!asks("```\nwhy?\n```"));
    assert!(asks(":::loud Ship it? :::"));
    assert!(!asks("Example:\n\n    Continue?"));
    assert!(!asks(":::slam ```text\nwhy?\n```\n:::"));

    let question = agent(4, "Plan ready.\nWant me to start?");
    let offered = offer(&idle(vec![question.clone()]), None).expect("offered");
    assert_eq!(offered.steps, ["Yes"]);
    assert!(offered.asks);
    // Dismissed, it offers nothing.
    assert_eq!(offer(&idle(vec![question]), Some(EntryId(4))), None);
    // The agent's own suggestions win over Yes.
    let own = offer(&idle(vec![agent(5, "Which one?\n::next The first")]), None).expect("own");
    assert_eq!(
        (own.steps.as_slice(), own.asks),
        (&["The first".to_owned()][..], false)
    );
}

#[test]
fn yes_comes_before_the_live_recommendations() {
    use crate::chat::next_steps::current;
    use sheprd_remote_control::control::recommendations::{Hint, Recommendations};

    let live = Recommendations {
        hints: vec![Hint {
            key: "commit".into(),
            label: "Commit".into(),
            shortcut: None,
            step: Default::default(),
        }],
        ..Default::default()
    };
    let transcript = idle(vec![agent(1, "Want me to push it too?")]);
    let (offer, chips) =
        current(&transcript, None, &[], &live, &TextShortcuts::default()).expect("offered");
    assert!(offer.asks);
    assert_eq!(
        chips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
        ["Yes", "Commit"]
    );
    // Still three at most, as on the phones.
    let hint = |key: &str| Hint {
        key: key.into(),
        label: key.into(),
        shortcut: None,
        step: Default::default(),
    };
    let full = Recommendations {
        hints: vec![hint("A"), hint("B"), hint("C")],
        ..Default::default()
    };
    let (_, chips) =
        current(&transcript, None, &[], &full, &TextShortcuts::default()).expect("offered");
    assert_eq!(
        chips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
        ["Yes", "A", "B"]
    );
}
