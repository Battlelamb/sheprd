use super::*;
use p256::ecdsa::{SigningKey, signature::Signer};
use sheprd_bots::{
    BackgroundRunKind, BotHome, BotSlug, DreamEvery, ItemActor, ItemQuestion, ItemStatus, NewItem,
    NewSuggestion, Origin, TriggerSchedule, WaitKind, WaitState,
};

struct Harness {
    state_dir: tempfile::TempDir,
    bots_root: tempfile::TempDir,
    creds: credentials::Credentials,
}

impl Harness {
    fn new() -> Result<Self> {
        let state_dir = tempfile::tempdir()?;
        let bots_root = tempfile::tempdir()?;
        let creds =
            credentials::Credentials::isolated(state_dir.path().join("creds")).with_env(false);
        Ok(Self {
            state_dir,
            bots_root,
            creds,
        })
    }

    fn owner(&self, action: Owner) -> Result<View> {
        owner_with_bots_root(
            self.state_dir.path(),
            Some(self.bots_root.path()),
            action,
            &self.creds,
        )
    }

    fn recipient(&self, signed: Signed) -> Result<View> {
        recipient_with(self.state_dir.path(), signed, &self.creds)
    }

    fn bot_home(&self, slug: &str) -> Result<BotHome> {
        let parsed = BotSlug::parse(slug)?;
        Ok(BotHome::open_in(self.bots_root.path(), parsed)?)
    }
}

fn sign_guest(grant: Uuid, key: &SigningKey, body: &str) -> Signed {
    let nonce = Uuid::new_v4();
    let message = format!("sheprd-bot-v1\n{grant}\n{nonce}\n{body}");
    let signature: Signature = key.sign(message.as_bytes());
    Signed {
        grant,
        nonce,
        body: body.to_owned(),
        signature: B64.encode(signature.to_bytes()),
    }
}

#[test]
fn coordinator_lifecycle_soul_memory_undo_and_forget() -> Result<()> {
    let h = Harness::new()?;

    // Empty initially.
    let empty = h.owner(Owner::CoordinatorList)?;
    assert!(empty.coordinators.is_empty());
    assert!(empty.coordinator.is_none());

    // Create a coordinator bot with custom slug, repos, and starter SOUL.md.
    let created = h.owner(Owner::CoordinatorCreate {
        name: "Release Captain".into(),
        slug: Some("release-captain".into()),
        agent: Some("claude".into()),
        model: Some("claude-sonnet-4".into()),
        observed_repos: Some(vec![
            "/repos/sheprd".into(),
            "/repos/sheprd".into(),
            "/repos/relay".into(),
        ]),
        soul: Some("# Release Captain\n\nShip clean releases.".into()),
    })?;
    assert_eq!(created.coordinators.len(), 1);
    assert_eq!(created.coordinators[0].slug.as_str(), "release-captain");
    assert_eq!(
        created.coordinators[0].observed_repos,
        vec!["/repos/sheprd", "/repos/relay"]
    );
    assert!(!created.coordinators[0].can_undo_memory);

    let detail = created.coordinator.as_ref().expect("detail");
    assert_eq!(detail.config.name, "Release Captain");
    assert_eq!(detail.config.agent, "claude");
    assert_eq!(detail.config.model, "claude-sonnet-4");
    assert_eq!(detail.soul, "# Release Captain\n\nShip clean releases.");
    assert!(detail.memory.is_empty());
    assert!(!detail.can_undo_memory);

    // Duplicate slug is rejected with Conflict.
    let dup = h.owner(Owner::CoordinatorCreate {
        name: "Another".into(),
        slug: Some("release-captain".into()),
        agent: None,
        model: None,
        observed_repos: None,
        soul: None,
    });
    assert!(matches!(
        dup,
        Err(Error::Coordinator(sheprd_bots::Error::Conflict(_)))
    ));

    // Owner::List also surfaces coordinator summaries alongside legacy bots.
    let listed = h.owner(Owner::List)?;
    assert_eq!(listed.coordinators.len(), 1);
    assert_eq!(listed.coordinators[0].slug.as_str(), "release-captain");

    // Save SOUL.md.
    let updated_soul = h.owner(Owner::CoordinatorSaveSoul {
        slug: "release-captain".into(),
        content: "# Release Captain\n\nAlways verify changelog.".into(),
    })?;
    assert_eq!(
        updated_soul.coordinator.as_ref().expect("detail").soul,
        "# Release Captain\n\nAlways verify changelog."
    );

    // Save MEMORY.md (creates snapshot before overwrite so Undo works).
    let mem_v1 = "- Always run release smoke tests\n- 2026-12-01 Cut v1.2 on Tuesday\n- 2026-12-02 Verify Android signing key\n";
    let saved_mem = h.owner(Owner::CoordinatorSaveMemory {
        slug: "release-captain".into(),
        content: mem_v1.into(),
    })?;
    let d1 = saved_mem.coordinator.as_ref().expect("detail");
    assert_eq!(d1.memory, mem_v1);
    assert!(d1.can_undo_memory);
    assert!(saved_mem.coordinators[0].can_undo_memory);

    // Undo restores previous (empty) MEMORY.md and consumes the snapshot.
    let undone = h.owner(Owner::CoordinatorUndoMemory {
        slug: "release-captain".into(),
    })?;
    let d_undo = undone.coordinator.as_ref().expect("detail");
    assert!(d_undo.memory.is_empty());
    assert!(!d_undo.can_undo_memory);
    assert!(!undone.coordinators[0].can_undo_memory);

    // Undoing with no snapshot fails with NotFound.
    assert!(matches!(
        h.owner(Owner::CoordinatorUndoMemory {
            slug: "release-captain".into(),
        }),
        Err(Error::Coordinator(sheprd_bots::Error::NotFound(_)))
    ));

    // Re-save memory, then forget matching lines.
    h.owner(Owner::CoordinatorSaveMemory {
        slug: "release-captain".into(),
        content: mem_v1.into(),
    })?;
    let forgotten = h.owner(Owner::CoordinatorForgetMemory {
        slug: "release-captain".into(),
        query: "android signing".into(),
    })?;
    let d_forgot = forgotten.coordinator.as_ref().expect("detail");
    assert!(!d_forgot.memory.contains("Android signing"));
    assert!(d_forgot.memory.contains("release smoke tests"));
    assert!(d_forgot.can_undo_memory);

    // Archived line is preserved in memory/archive.md.
    let home = h.bot_home("release-captain")?;
    assert!(home.read_archive()?.contains("Verify Android signing key"));

    // Topic files appear in detail.topics.
    home.append_topic("android-releases", &["- Use play-console lane".into()])?;
    let reread = h.owner(Owner::CoordinatorRead {
        slug: "release-captain".into(),
    })?;
    assert_eq!(
        reread.coordinator.as_ref().expect("detail").topics,
        vec!["android-releases"]
    );

    // Update config (paused, dream, look_around) and verify watermarks survive.
    let mut cfg = home.read_config()?;
    cfg.dream.last_run_at = Some(1_700_000_000);
    cfg.dream.last_through_at = Some(1_700_000_000);
    cfg.look_around.last_run_at = Some(1_700_000_100);
    home.write_config(&cfg)?;

    let updated_cfg = h.owner(Owner::CoordinatorUpdateConfig {
        slug: "release-captain".into(),
        name: Some("Release Lead".into()),
        agent: Some("codex".into()),
        model: Some("gpt-5".into()),
        observed_repos: Some(vec!["/repos/sheprd".into()]),
        paused: Some(true),
        dream: Some(DreamConfig {
            enabled: true,
            at: "04:30".into(),
            every: DreamEvery::Week,
            include_observed_repos: false,
            last_run_at: None,
            last_through_at: None,
        }),
        look_around: Some(LookAroundConfig {
            enabled: false,
            every_hours: 6,
            start_hour: 9,
            end_hour: 18,
            weekdays_only: true,
            focus: "release blockers".into(),
            last_run_at: None,
        }),
    })?;
    let d_cfg = &updated_cfg.coordinator.as_ref().expect("detail").config;
    assert_eq!(d_cfg.name, "Release Lead");
    assert_eq!(d_cfg.agent, "codex");
    assert_eq!(d_cfg.model, "gpt-5");
    assert!(d_cfg.paused);
    assert_eq!(d_cfg.dream.at, "04:30");
    assert_eq!(d_cfg.dream.every, DreamEvery::Week);
    assert_eq!(d_cfg.dream.last_run_at, Some(1_700_000_000));
    assert_eq!(d_cfg.dream.last_through_at, Some(1_700_000_000));
    assert_eq!(d_cfg.look_around.last_run_at, Some(1_700_000_100));
    assert_eq!(d_cfg.look_around.focus, "release blockers");

    // Delete coordinator bot.
    let deleted = h.owner(Owner::CoordinatorDelete {
        slug: "release-captain".into(),
    })?;
    assert!(deleted.coordinators.is_empty());
    assert!(deleted.coordinator.is_none());
    assert!(matches!(
        h.owner(Owner::CoordinatorRead {
            slug: "release-captain".into(),
        }),
        Err(Error::Coordinator(sheprd_bots::Error::NotFound(_)))
    ));
    Ok(())
}

#[test]
fn coordinator_items_needs_you_answer_and_update() -> Result<()> {
    let h = Harness::new()?;
    h.owner(Owner::CoordinatorCreate {
        name: "Triage Bot".into(),
        slug: None,
        agent: None,
        model: None,
        observed_repos: None,
        soul: None,
    })?;

    let home = h.bot_home("triage-bot")?;
    let mut store = home.store()?;
    let now = 1_700_000_000;
    let item = store.add_item(
        NewItem {
            title: "Ship iOS beta".into(),
            description: "Prepare TestFlight build".into(),
            done_means: "Build uploaded".into(),
            status: ItemStatus::Working,
            origin: Origin::Desktop,
            thread_id: None,
        },
        now,
    )?;
    store.update_item(
        item.number,
        ItemUpdate {
            status: Some(ItemStatus::NeedsYou),
            question: Some(ItemQuestion {
                ask: "Include experimental bots tab?".into(),
                options: vec!["Yes".into(), "No".into()],
                recommended: Some(0),
            }),
            ..Default::default()
        },
        ItemActor::Bot,
        now + 10,
    )?;
    store.record_background_run(
        BackgroundRunKind::LookAround,
        None,
        now + 20,
        Some(now + 25),
        true,
        "Scanned open PRs",
    )?;
    drop(store);

    // Verify summary counts reflect the NeedsYou item.
    let before = h.owner(Owner::CoordinatorRead {
        slug: "triage-bot".into(),
    })?;
    assert_eq!(before.coordinators[0].needs_you_count, 1);
    assert_eq!(before.coordinators[0].active_items_count, 1);
    let d_before = before.coordinator.as_ref().expect("detail");
    assert_eq!(d_before.items.len(), 1);
    assert_eq!(d_before.items[0].status, ItemStatus::NeedsYou);
    assert_eq!(d_before.recent_runs.len(), 1);

    // Stale question text must be rejected before transitioning the item.
    let wrong_ask = h.owner(Owner::CoordinatorAnswerItem {
        slug: "triage-bot".into(),
        number: item.number,
        answer: "Wrong card".into(),
        expected_version: Some(d_before.items[0].version),
        expected_ask: Some("Different older question?".into()),
    });
    assert!(matches!(
        wrong_ask,
        Err(Error::Coordinator(sheprd_bots::Error::Conflict(_)))
    ));

    // Answer the NeedsYou item via Owner::CoordinatorAnswerItem.
    let answered = h.owner(Owner::CoordinatorAnswerItem {
        slug: "triage-bot".into(),
        number: item.number,
        answer: "Yes, enable behind flag".into(),
        expected_version: Some(d_before.items[0].version),
        expected_ask: Some("Include experimental bots tab?".into()),
    })?;
    // Answering again now that the item is Working must conflict (stale card).
    let stale = h.owner(Owner::CoordinatorAnswerItem {
        slug: "triage-bot".into(),
        number: item.number,
        answer: "Second late answer".into(),
        expected_version: Some(d_before.items[0].version),
        expected_ask: None,
    });
    assert!(matches!(
        stale,
        Err(Error::Coordinator(sheprd_bots::Error::Conflict(_)))
    ));
    // And the owner's answer was durably queued for bot delivery.
    let pending = home.store().unwrap().list_pending_deliveries(10).unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].prompt.contains("Yes, enable behind flag"));
    assert_eq!(answered.coordinators[0].needs_you_count, 0);
    assert_eq!(answered.coordinators[0].active_items_count, 1);
    let d_after = answered.coordinator.as_ref().expect("detail");
    assert_eq!(d_after.items[0].status, ItemStatus::Working);
    assert!(d_after.items[0].question.is_none());

    // Confirm owner event was recorded in SQLite.
    let events = home.store()?.list_item_events(item.number, 20)?;
    assert!(events.iter().any(|e| {
        e.actor == ItemActor::Owner && e.kind == "comment" && e.body == "Yes, enable behind flag"
    }));

    // Close the item via Owner::CoordinatorUpdateItem.
    let closed = h.owner(Owner::CoordinatorUpdateItem {
        slug: "triage-bot".into(),
        number: item.number,
        update: ItemUpdate {
            status: Some(ItemStatus::Done),
            close_note: Some("Uploaded build 42".into()),
            ..Default::default()
        },
    })?;
    assert_eq!(closed.coordinators[0].active_items_count, 0);
    assert_eq!(
        closed.coordinator.as_ref().expect("detail").items[0].status,
        ItemStatus::Done
    );
    Ok(())
}

#[test]
fn coordinator_suggestions_triggers_and_waits() -> Result<()> {
    let h = Harness::new()?;
    h.owner(Owner::CoordinatorCreate {
        name: "Ops Bot".into(),
        slug: Some("ops-bot".into()),
        agent: None,
        model: None,
        observed_repos: None,
        soul: None,
    })?;

    let home = h.bot_home("ops-bot")?;
    let mut store = home.store()?;
    let s1 = store.add_suggestion(
        NewSuggestion {
            title: "Bump Rust toolchain".into(),
            why: "New patch release fixes clippy ICE".into(),
            ask: "Update rust-toolchain.toml and run CI".into(),
            link: Some("https://example.com/pr/1".into()),
        },
        1_700_000_000,
    )?;
    let s2 = store.add_suggestion(
        NewSuggestion {
            title: "Prune stale branches".into(),
            why: "12 merged branches remain".into(),
            ask: "Delete merged remote branches".into(),
            link: None,
        },
        1_700_000_001,
    )?;
    drop(store);

    let initial = h.owner(Owner::CoordinatorRead {
        slug: "ops-bot".into(),
    })?;
    assert_eq!(initial.coordinators[0].open_suggestions_count, 2);

    // Accept one suggestion, dismiss the other.
    let accepted = h.owner(Owner::CoordinatorSetSuggestion {
        slug: "ops-bot".into(),
        id: s1.id,
        state: SuggestionState::Accepted,
    })?;
    assert_eq!(accepted.coordinators[0].open_suggestions_count, 1);

    // Accepting queues the suggestion's ask for bot delivery (idempotent on repeat).
    let pending_after_accept = home.store()?.list_pending_deliveries(10)?;
    assert_eq!(pending_after_accept.len(), 1);
    assert_eq!(pending_after_accept[0].kind, "suggestion");
    assert!(
        pending_after_accept[0]
            .prompt
            .contains("Update rust-toolchain.toml and run CI")
    );
    assert!(
        pending_after_accept[0]
            .prompt
            .contains("BEGIN accepted_suggestion_ask")
    );
    let _ = h.owner(Owner::CoordinatorSetSuggestion {
        slug: "ops-bot".into(),
        id: s1.id,
        state: SuggestionState::Accepted,
    })?;
    assert_eq!(home.store()?.list_pending_deliveries(10)?.len(), 1);

    let dismissed = h.owner(Owner::CoordinatorSetSuggestion {
        slug: "ops-bot".into(),
        id: s2.id,
        state: SuggestionState::Dismissed,
    })?;
    assert_eq!(dismissed.coordinators[0].open_suggestions_count, 0);
    let d_sug = &dismissed.coordinator.as_ref().expect("detail").suggestions;
    assert_eq!(
        d_sug.iter().find(|s| s.id == s1.id).map(|s| s.state),
        Some(SuggestionState::Accepted)
    );
    assert_eq!(
        d_sug.iter().find(|s| s.id == s2.id).map(|s| s.state),
        Some(SuggestionState::Dismissed)
    );

    // Create, toggle, and delete a trigger.
    let with_trigger = h.owner(Owner::CoordinatorCreateTrigger {
        slug: "ops-bot".into(),
        trigger: NewTrigger {
            name: "morning-ci".into(),
            schedule: TriggerSchedule::At {
                time: "08:30".into(),
                days: Some("weekdays".into()),
                tz: Some("America/Los_Angeles".into()),
            },
            prompt: "Summarize overnight CI failures".into(),
            precheck: Some("git status --short".into()),
            thread_id: None,
            enabled: true,
        },
    })?;
    let trigger = &with_trigger.coordinator.as_ref().expect("detail").triggers[0];
    assert_eq!(trigger.name, "morning-ci");
    assert!(trigger.enabled);
    let trigger_id = trigger.id;

    let toggled = h.owner(Owner::CoordinatorToggleTrigger {
        slug: "ops-bot".into(),
        id: trigger_id,
        enabled: false,
    })?;
    assert!(!toggled.coordinator.as_ref().expect("detail").triggers[0].enabled);

    let deleted_trigger = h.owner(Owner::CoordinatorDeleteTrigger {
        slug: "ops-bot".into(),
        id: trigger_id,
    })?;
    assert!(
        deleted_trigger
            .coordinator
            .as_ref()
            .expect("detail")
            .triggers
            .is_empty()
    );

    // Create and cancel waits.
    let with_wait = h.owner(Owner::CoordinatorCreateWait {
        slug: "ops-bot".into(),
        wait: NewWait {
            name: "pr-42-ci".into(),
            kind: WaitKind::Pr {
                repo: "acme/sheprd".into(),
                number: 42,
            },
            prompt: "Merge PR #42 if green".into(),
            item_number: None,
            thread_id: None,
            deadline_at: Some(1_900_000_000),
        },
    })?;
    assert_eq!(with_wait.coordinators[0].active_waits_count, 1);
    let wait_id = with_wait.coordinator.as_ref().expect("detail").waits[0].id;

    let canceled_wait = h.owner(Owner::CoordinatorCancelWait {
        slug: "ops-bot".into(),
        id: wait_id,
    })?;
    assert_eq!(canceled_wait.coordinators[0].active_waits_count, 0);
    assert_eq!(
        canceled_wait.coordinator.as_ref().expect("detail").waits[0].state,
        WaitState::Canceled
    );
    Ok(())
}

#[test]
fn owner_json_wire_format_and_validation() -> Result<()> {
    let h = Harness::new()?;

    // Deserialize coordinator ops from JSON strings as paired phones send them.
    let create_req: Owner = serde_json::from_str(
        r#"{"op":"coordinator_create","name":"Wire Bot","observed_repos":["/tmp/repo"]}"#,
    )?;
    let created = h.owner(create_req)?;
    assert_eq!(created.coordinators[0].slug.as_str(), "wire-bot");

    let read_req: Owner = serde_json::from_str(r#"{"op":"coordinator_read","slug":"wire-bot"}"#)?;
    let read = h.owner(read_req)?;
    assert_eq!(
        read.coordinator.as_ref().expect("detail").config.name,
        "Wire Bot"
    );

    // Invalid dream time and invalid look_around hours are rejected.
    let bad_dream = h.owner(Owner::CoordinatorUpdateConfig {
        slug: "wire-bot".into(),
        name: None,
        agent: None,
        model: None,
        observed_repos: None,
        paused: None,
        dream: Some(DreamConfig {
            at: "25:99".into(),
            ..Default::default()
        }),
        look_around: None,
    });
    assert!(matches!(
        bad_dream,
        Err(Error::Coordinator(sheprd_bots::Error::InvalidInput(_)))
    ));

    let bad_look = h.owner(Owner::CoordinatorUpdateConfig {
        slug: "wire-bot".into(),
        name: None,
        agent: None,
        model: None,
        observed_repos: None,
        paused: None,
        dream: None,
        look_around: Some(LookAroundConfig {
            every_hours: 0,
            ..Default::default()
        }),
    });
    assert!(matches!(
        bad_look,
        Err(Error::Coordinator(sheprd_bots::Error::InvalidInput(_)))
    ));

    // Path traversal slug is rejected.
    assert!(matches!(
        h.owner(Owner::CoordinatorRead {
            slug: "../etc".into(),
        }),
        Err(Error::Coordinator(sheprd_bots::Error::InvalidSlug(_)))
    ));

    // Empty View omits coordinator fields for backwards compatibility.
    let default_json = serde_json::to_string(&View::default())?;
    assert!(!default_json.contains("coordinators"));
    assert!(!default_json.contains("coordinator"));
    Ok(())
}

#[test]
fn guest_views_and_signed_requests_are_strictly_isolated_from_coordinators() -> Result<()> {
    let h = Harness::new()?;

    // Populate a coordinator bot with distinct canary secrets across every surface.
    h.owner(Owner::CoordinatorCreate {
        name: "Secret Coordinator".into(),
        slug: Some("secret-coord".into()),
        agent: Some("claude".into()),
        model: Some("claude-sonnet-4".into()),
        observed_repos: Some(vec!["/private/canary-repo".into()]),
        soul: Some("CANARY_SOUL_SECRET".into()),
    })?;
    h.owner(Owner::CoordinatorSaveMemory {
        slug: "secret-coord".into(),
        content: "- CANARY_MEMORY_SECRET\n".into(),
    })?;
    let home = h.bot_home("secret-coord")?;
    let mut store = home.store()?;
    store.add_item(
        NewItem {
            title: "CANARY_ITEM_SECRET".into(),
            ..Default::default()
        },
        1_700_000_000,
    )?;
    store.add_suggestion(
        NewSuggestion {
            title: "CANARY_SUGGESTION_SECRET".into(),
            why: "why".into(),
            ask: "ask".into(),
            link: None,
        },
        1_700_000_000,
    )?;
    drop(store);
    h.owner(Owner::CoordinatorCreateTrigger {
        slug: "secret-coord".into(),
        trigger: NewTrigger {
            name: "canary-trigger".into(),
            schedule: TriggerSchedule::Every {
                interval: "1h".into(),
            },
            prompt: "CANARY_TRIGGER_SECRET".into(),
            precheck: None,
            thread_id: None,
            enabled: true,
        },
    })?;
    h.owner(Owner::CoordinatorCreateWait {
        slug: "secret-coord".into(),
        wait: NewWait {
            name: "canary-wait".into(),
            kind: WaitKind::At {
                fire_at: 1_900_000_000,
            },
            prompt: "CANARY_WAIT_SECRET".into(),
            item_number: None,
            thread_id: None,
            deadline_at: None,
        },
    })?;

    // Create a legacy shared bot and guest grant.
    let legacy = h.owner(Owner::Create {
        profile: Profile {
            name: "Public Helper".into(),
            model: "local".into(),
            ..Default::default()
        },
        revision: 0,
    })?;
    let bot_id = legacy.bots[0].id;
    let guest_key = SigningKey::from_slice(&[11; 32]).map_err(|_| Error::Key)?;
    let invited = h.owner(Owner::Invite {
        bot: bot_id,
        label: "Guest".into(),
        key: B64.encode(guest_key.verifying_key().to_sec1_bytes().as_ref()),
        brief: "Answer public FAQ".into(),
        revision: 0,
    })?;
    let grant = invited.invitations[0].id;

    // Every guest view must exclude coordinators & coordinator data completely.
    for op_body in [
        r#"{"op":"read"}"#,
        r#"{"op":"accept","revision":0}"#,
        r#"{"op":"new","revision":1}"#,
        r#"{"op":"check"}"#,
    ] {
        let view = h.recipient(sign_guest(grant, &guest_key, op_body))?;
        assert!(view.coordinators.is_empty());
        assert!(view.coordinator.is_none());
        let json = serde_json::to_string(&view)?;
        for forbidden in [
            "coordinators",
            "coordinator",
            "secret-coord",
            "CANARY_SOUL_SECRET",
            "CANARY_MEMORY_SECRET",
            "canary-repo",
            "CANARY_ITEM_SECRET",
            "CANARY_SUGGESTION_SECRET",
            "CANARY_TRIGGER_SECRET",
            "CANARY_WAIT_SECRET",
        ] {
            assert!(
                !json.contains(forbidden),
                "guest response leaked {forbidden} for {op_body}: {json}"
            );
        }
    }

    // Signed guest envelopes attempting ANY coordinator op must be rejected.
    let forbidden_ops = [
        r#"{"op":"coordinator_list"}"#,
        r#"{"op":"coordinator_read","slug":"secret-coord"}"#,
        r#"{"op":"coordinator_create","name":"Evil"}"#,
        r#"{"op":"coordinator_delete","slug":"secret-coord"}"#,
        r#"{"op":"coordinator_update_config","slug":"secret-coord","paused":true}"#,
        r#"{"op":"coordinator_save_soul","slug":"secret-coord","content":"pwned"}"#,
        r#"{"op":"coordinator_save_memory","slug":"secret-coord","content":"pwned"}"#,
        r#"{"op":"coordinator_undo_memory","slug":"secret-coord"}"#,
        r#"{"op":"coordinator_forget_memory","slug":"secret-coord","query":"secret"}"#,
        r#"{"op":"coordinator_answer_item","slug":"secret-coord","number":1,"answer":"yes"}"#,
        r#"{"op":"coordinator_update_item","slug":"secret-coord","number":1,"update":{}}"#,
        r#"{"op":"coordinator_set_suggestion","slug":"secret-coord","id":"00000000-0000-0000-0000-000000000000","state":"accepted"}"#,
        r#"{"op":"coordinator_create_trigger","slug":"secret-coord","trigger":{"name":"x","schedule":{"kind":"every","interval":"1m"},"prompt":"p"}}"#,
        r#"{"op":"coordinator_toggle_trigger","slug":"secret-coord","id":"00000000-0000-0000-0000-000000000000","enabled":false}"#,
        r#"{"op":"coordinator_delete_trigger","slug":"secret-coord","id":"00000000-0000-0000-0000-000000000000"}"#,
        r#"{"op":"coordinator_create_wait","slug":"secret-coord","wait":{"name":"x","kind":{"kind":"at","fire_at":1},"prompt":"p"}}"#,
        r#"{"op":"coordinator_cancel_wait","slug":"secret-coord","id":"00000000-0000-0000-0000-000000000000"}"#,
    ];
    for payload in forbidden_ops {
        let err = h.recipient(sign_guest(grant, &guest_key, payload));
        assert!(
            matches!(err, Err(Error::Json(_))),
            "expected guest recipient to reject {payload}"
        );
    }

    // Verify coordinator state on disk was untouched by guest requests.
    assert_eq!(home.read_soul()?, "CANARY_SOUL_SECRET");
    assert_eq!(home.read_memory()?, "- CANARY_MEMORY_SECRET\n");
    Ok(())
}

#[cfg(feature = "server")]
#[tokio::test]
async fn http_recipient_rejects_coordinator_ops_and_enforces_body_limits() {
    use crate::web::tests::{post, send, signed_in, state};
    use axum::http::{HeaderValue, StatusCode, header};
    use serde_json::{Value, json};

    let dir = tempfile::tempdir().unwrap();
    let shared = state(dir.path());
    let (_, token) = signed_in(&shared, 17);

    // Unauthenticated coordinator call is rejected with 401.
    let (unauth_code, _, _) = send(
        &shared,
        post("/api/v2/bots", json!({"op": "coordinator_list"})),
    )
    .await;
    assert_eq!(unauth_code, StatusCode::UNAUTHORIZED);

    // Create a legacy bot and grant to exercise /api/v2/bots/recipient.
    let mut create_req = post(
        "/api/v2/bots",
        json!({
            "op": "create",
            "revision": 0,
            "profile": { "name": "Kite", "model": "local" }
        }),
    );
    create_req.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    let (code, _, body) = send(&shared, create_req).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    let bot_id = created["bots"][0]["id"].as_str().unwrap();

    let key = SigningKey::from_slice(&[23; 32]).unwrap();
    let mut invite_req = post(
        "/api/v2/bots",
        json!({
            "op": "invite",
            "bot": bot_id,
            "revision": 0,
            "label": "Sam",
            "brief": "Public help",
            "key": B64.encode(key.verifying_key().to_sec1_bytes().as_ref())
        }),
    );
    invite_req.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    let (code, _, body) = send(&shared, invite_req).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let invited: Value = serde_json::from_str(&body).unwrap();
    let grant = invited["invitations"][0]["id"].as_str().unwrap();

    // Valid guest read succeeds and never includes coordinator fields.
    let (_, _, ch_body) = send(&shared, post("/api/v2/bots/challenge", json!({}))).await;
    let nonce = serde_json::from_str::<Value>(&ch_body).unwrap()["nonce"]
        .as_str()
        .unwrap()
        .to_owned();
    let inner_read = r#"{"op":"read"}"#;
    let sig: Signature =
        key.sign(format!("sheprd-bot-v1\n{grant}\n{nonce}\n{inner_read}").as_bytes());
    let (code, _, reply) = send(
        &shared,
        post(
            "/api/v2/bots/recipient",
            json!({
                "grant": grant,
                "nonce": nonce,
                "body": inner_read,
                "signature": B64.encode(sig.to_bytes())
            }),
        ),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{reply}");
    assert!(!reply.contains("coordinators"));
    assert!(!reply.contains("coordinator"));

    // Validly signed guest request attempting coordinator_list is rejected (400).
    let (_, _, ch_body) = send(&shared, post("/api/v2/bots/challenge", json!({}))).await;
    let nonce = serde_json::from_str::<Value>(&ch_body).unwrap()["nonce"]
        .as_str()
        .unwrap()
        .to_owned();
    let inner_coord = r#"{"op":"coordinator_list"}"#;
    let sig: Signature =
        key.sign(format!("sheprd-bot-v1\n{grant}\n{nonce}\n{inner_coord}").as_bytes());
    let (code, _, _) = send(
        &shared,
        post(
            "/api/v2/bots/recipient",
            json!({
                "grant": grant,
                "nonce": nonce,
                "body": inner_coord,
                "signature": B64.encode(sig.to_bytes())
            }),
        ),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // /api/v2/bots/recipient stays capped at 32 KiB (returns 413 for 40 KiB body).
    let oversized_guest = post(
        "/api/v2/bots/recipient",
        json!({
            "grant": grant,
            "nonce": Uuid::new_v4(),
            "body": "x".repeat(40 * 1024),
            "signature": "sig"
        }),
    );
    let (guest_limit_code, _, _) = send(&shared, oversized_guest).await;
    assert_eq!(guest_limit_code, StatusCode::PAYLOAD_TOO_LARGE);

    // /api/v2/bots allows owner payloads > 32 KiB up to 256 KiB (64 KiB body
    // reaches handler and fails slug validation with 400 instead of 413).
    let mut medium_owner = post(
        "/api/v2/bots",
        json!({
            "op": "coordinator_save_soul",
            "slug": "INVALID SLUG!",
            "content": "a".repeat(64 * 1024)
        }),
    );
    medium_owner.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    let (medium_code, _, _) = send(&shared, medium_owner).await;
    assert_eq!(medium_code, StatusCode::BAD_REQUEST);

    // /api/v2/bots rejects payloads above 256 KiB with 413.
    let mut huge_owner = post(
        "/api/v2/bots",
        json!({
            "op": "coordinator_save_soul",
            "slug": "INVALID SLUG!",
            "content": "a".repeat(270 * 1024)
        }),
    );
    huge_owner.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    let (huge_code, _, _) = send(&shared, huge_owner).await;
    assert_eq!(huge_code, StatusCode::PAYLOAD_TOO_LARGE);
}

#[test]
fn live_bot_prompt_send_bounds_stalled_writes_and_reads() {
    use sheprd_client::private_endpoint::{Listener, release};
    use std::time::{Duration, Instant};

    #[cfg(unix)]
    let _tmp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let address = _tmp.path().join("stalled-bot.sock");
    #[cfg(windows)]
    let address = std::path::PathBuf::from(format!(
        r"\\.\pipe\sheprd-bot-stall-test-{}",
        Uuid::new_v4().simple()
    ));

    let listener = Listener::bind(&address).unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        // Accept and hold the connection open without reading or writing a byte.
        let _conn = listener.accept();
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
    });

    let huge_prompt = "x".repeat(256 * 1024);
    let start = Instant::now();
    let sent = coordinator::try_send_live_bot_prompt_to_address(
        &address,
        &huge_prompt,
        Duration::from_millis(250),
    );
    assert!(!sent);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "live send stalled for {:?}",
        start.elapsed()
    );
    let _ = done_tx.send(());
    let _ = server.join();
    release(&address);
}
