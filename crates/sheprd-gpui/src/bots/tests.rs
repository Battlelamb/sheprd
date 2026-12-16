//! Unit tests for Bots panel command tokenization, Coordinator UI state transitions,
//! synchronous pending/error handling, demo-mode isolation, and background store workers.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{
    coordinator::{
        BeginOutcome, BotDetail, BotSummary, CoordinatorState, CoordinatorTab, PendingOp,
        add_item_in, add_observed_repo_entry, answer_item_in, cancel_wait_in, create_bot_in,
        delete_bot_in, delete_trigger_in, format_run_kind, format_schedule, format_wait_kind,
        load_bot_detail_in, load_bot_summaries_in, resolve_new_bot_slug, save_memory_in,
        save_soul_in, set_suggestion_state_in, toggle_trigger_in, undo_memory_in, update_config_in,
    },
    format_command_tokens,
    home_chat::{
        bot_mcp_server_json, compose_home_chat_prompt, home_chat_extra_args, model_carry_settings,
    },
    parse_command_tokens,
};
use sheprd_bots::{
    BackgroundRunKind, BotConfig, BotHome, BotSlug, Error as BotError, Item, ItemActor,
    ItemQuestion, ItemStatus, ItemUpdate, NewItem, NewSuggestion, NewTrigger, NewWait, Origin,
    PendingDelivery, SuggestionState, TriggerSchedule, WaitKind,
};
use sheprd_chat_protocol::{Agent, OptionValue};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn slug(raw: &str) -> BotSlug {
    BotSlug::parse(raw).expect("valid test slug")
}

fn summary(raw_slug: &str, name: &str, needs_you_count: usize) -> BotSummary {
    BotSummary {
        slug: slug(raw_slug),
        name: name.to_owned(),
        agent: "claude".to_owned(),
        paused: false,
        observed_repos_count: 1,
        needs_you_count,
        home_path: PathBuf::from(format!("/tmp/bots/{raw_slug}")),
    }
}

fn sample_detail(raw_slug: &str, name: &str, paused: bool, needs_you: usize) -> BotDetail {
    let bot_slug = slug(raw_slug);
    let mut config = BotConfig::new(bot_slug.clone(), name, 100);
    config.paused = paused;
    config.observed_repos = vec!["/code/sheprd".to_owned()];
    let items = (0..needs_you)
        .map(|idx| Item {
            number: (idx + 1) as i64,
            title: format!("Decision {}", idx + 1),
            description: String::new(),
            done_means: String::new(),
            status: ItemStatus::NeedsYou,
            origin: Origin::Desktop,
            thread_id: None,
            question: Some(ItemQuestion {
                ask: "Proceed?".to_owned(),
                options: vec!["Yes".to_owned(), "No".to_owned()],
                recommended: Some(0),
            }),
            wait_note: None,
            close_note: None,
            snoozed_until: None,
            version: 1,
            created_at: 100,
            updated_at: 100,
            closed_at: None,
            links: Vec::new(),
        })
        .collect();
    BotDetail {
        home_path: PathBuf::from(format!("/tmp/bots/{raw_slug}")),
        config,
        soul: "# Release\n".to_owned(),
        memory: "- 2026-01-01 Always check CI\n".to_owned(),
        snapshots: Vec::new(),
        items,
        suggestions: Vec::new(),
        triggers: Vec::new(),
        waits: Vec::new(),
        background_runs: Vec::new(),
    }
}

#[test]
fn command_tokens_handle_quotes_and_spaces() {
    assert_eq!(
        parse_command_tokens("my-acp --mode \"text only\" --flag"),
        vec!["my-acp", "--mode", "text only", "--flag"]
    );
    let original = vec![
        "my-acp".to_owned(),
        "don't".to_owned(),
        "say \"hi\"".to_owned(),
        r"a\b".to_owned(),
        "two words".to_owned(),
        "--flag".to_owned(),
    ];
    let formatted = format_command_tokens(&original);
    assert_eq!(parse_command_tokens(&formatted), original);
}

#[test]
fn begin_op_sets_pending_synchronously_and_blocks_double_submit() {
    let mut state = CoordinatorState {
        error: Some("stale error".to_owned()),
        status_notice: Some("old notice".to_owned()),
        ..Default::default()
    };

    assert_eq!(
        state.begin_op(PendingOp::AnsweringItem(7)),
        BeginOutcome::Started
    );
    assert_eq!(state.pending, Some(PendingOp::AnsweringItem(7)));
    assert!(state.error.is_none());
    assert!(state.status_notice.is_none());

    // A second concurrent click must be rejected without clobbering the active op.
    assert_eq!(state.begin_op(PendingOp::SavingSoul), BeginOutcome::Busy);
    assert_eq!(state.pending, Some(PendingOp::AnsweringItem(7)));
}

#[test]
fn finish_error_clears_pending_and_preserves_state_for_retry() {
    let mut state = CoordinatorState::default();
    state.apply_detail(sample_detail("release-bot", "Release Bot", false, 1));
    state.select_tab(CoordinatorTab::MemorySoul);
    assert_eq!(
        state.begin_op(PendingOp::SavingMemory),
        BeginOutcome::Started
    );

    state.finish_error("disk full");

    assert!(state.pending.is_none());
    assert_eq!(state.error.as_deref(), Some("disk full"));
    assert_eq!(state.selected, Some(slug("release-bot")));
    assert_eq!(state.tab, CoordinatorTab::MemorySoul);
    assert!(state.detail.is_some());
}

#[test]
fn demo_mode_guard_blocks_all_background_operations_and_clears_state() {
    let mut state = CoordinatorState::default();
    state.apply_detail(sample_detail("ops", "Ops", false, 2));
    assert_eq!(state.bots.len(), 1);

    state.set_demo_mode(true);
    assert!(state.demo_mode);
    assert!(state.loaded);
    assert!(state.bots.is_empty());
    assert!(state.selected.is_none());
    assert!(state.detail.is_none());

    assert_eq!(
        state.begin_op(PendingOp::LoadingList),
        BeginOutcome::BlockedByDemo
    );
    assert_eq!(
        state.begin_op(PendingOp::OpeningHomeChat),
        BeginOutcome::BlockedByDemo
    );
    assert!(state.pending.is_none());
}

#[test]
fn apply_list_selects_first_bot_and_preserves_existing_selection() {
    let mut state = CoordinatorState::default();
    let next = state.apply_list(vec![
        summary("alpha", "Alpha", 2),
        summary("beta", "Beta", 1),
    ]);
    assert_eq!(next, Some(slug("alpha")));
    assert_eq!(state.total_needs_you(), 3);

    // Selecting beta and refreshing keeps beta selected.
    state.selected = Some(slug("beta"));
    let next = state.apply_list(vec![
        summary("alpha", "Alpha", 0),
        summary("beta", "Beta", 4),
    ]);
    assert_eq!(next, Some(slug("beta")));
    assert_eq!(state.total_needs_you(), 4);

    // While creating a new bot, refreshing does not hijack the right pane.
    state.start_new_bot();
    assert!(state.creating);
    assert_eq!(state.apply_list(vec![summary("alpha", "Alpha", 1)]), None);
    state.cancel_new_bot();
    assert!(!state.creating);
}

#[test]
fn apply_detail_updates_sidebar_needs_you_badge_and_pause_state() {
    let mut state = CoordinatorState::default();
    state.apply_list(vec![summary("triage", "Triage", 0)]);
    state.apply_detail(sample_detail("triage", "Triage", true, 3));

    assert_eq!(state.bots.len(), 1);
    assert!(state.bots[0].paused);
    assert_eq!(state.bots[0].needs_you_count, 3);
    assert_eq!(state.total_needs_you(), 3);
}

#[test]
fn apply_deleted_advances_selection_and_clears_detail() {
    let mut state = CoordinatorState::default();
    state.apply_list(vec![
        summary("alpha", "Alpha", 0),
        summary("beta", "Beta", 1),
    ]);
    state.apply_detail(sample_detail("alpha", "Alpha", false, 0));
    state.request_delete();
    assert!(state.confirm_delete);

    let next = state.apply_deleted(&slug("alpha"));
    assert_eq!(next, Some(slug("beta")));
    assert!(!state.confirm_delete);
    assert!(state.detail.is_none());
    assert_eq!(state.bots.len(), 1);
}

#[test]
fn slug_resolution_and_observed_repo_validation() {
    assert!(resolve_new_bot_slug("   ", "").is_err());
    assert_eq!(
        resolve_new_bot_slug("Release Manager", "").expect("derived slug"),
        slug("release-manager")
    );
    assert_eq!(
        resolve_new_bot_slug("Release Manager", "rel-1").expect("explicit slug"),
        slug("rel-1")
    );
    assert!(resolve_new_bot_slug("Release Manager", "Bad Slug!").is_err());

    let mut repos = Vec::new();
    assert!(add_observed_repo_entry(&mut repos, "  ").is_err());
    add_observed_repo_entry(&mut repos, "/code/sheprd").expect("first repo");
    assert!(add_observed_repo_entry(&mut repos, "/code/sheprd").is_err());
    assert_eq!(repos, vec!["/code/sheprd"]);
}

#[test]
fn schedule_wait_and_run_kind_formatting() {
    assert_eq!(
        format_schedule(&TriggerSchedule::At {
            time: "09:00".to_owned(),
            days: Some("weekdays".to_owned()),
            tz: Some("America/Los_Angeles".to_owned()),
        }),
        "At 09:00 · weekdays (America/Los_Angeles)"
    );
    assert_eq!(
        format_schedule(&TriggerSchedule::Every {
            interval: "4h".to_owned()
        }),
        "Every 4h"
    );
    assert_eq!(
        format_schedule(&TriggerSchedule::Cron {
            expr: "0 3 * * *".to_owned(),
            tz: None
        }),
        "Cron `0 3 * * *`"
    );
    assert_eq!(
        format_wait_kind(&WaitKind::Pr {
            repo: "owner/repo".to_owned(),
            number: 42
        }),
        "PR owner/repo#42"
    );
    assert_eq!(format_run_kind(BackgroundRunKind::Dream), "Dream");
    assert_eq!(
        format_run_kind(BackgroundRunKind::LookAround),
        "Look-around"
    );
    assert_eq!(format_run_kind(BackgroundRunKind::Trigger), "Trigger");
    assert_eq!(format_run_kind(BackgroundRunKind::Wait), "Wait");
}

#[test]
fn worker_create_list_answer_needs_you_and_add_item() {
    let dir = TempDir::new().expect("tempdir");
    let bot_slug = slug("release");
    let created = create_bot_in(
        dir.path(),
        "Release Bot",
        bot_slug.clone(),
        "codex",
        Some("# Release Bot\n"),
        1_000,
    )
    .expect("create bot");
    assert_eq!(created.config.agent, "codex");
    assert_eq!(created.soul, "# Release Bot\n");

    // Seed a NeedsYou item through the real store.
    let home = BotHome::open_in(dir.path(), bot_slug.clone()).expect("open home");
    let mut store = home.store().expect("open store");
    let item = store
        .add_item(
            NewItem {
                title: "Cut v1.2".to_owned(),
                description: "Tag release?".to_owned(),
                done_means: String::new(),
                status: ItemStatus::Working,
                origin: Origin::Desktop,
                thread_id: None,
            },
            1_001,
        )
        .expect("add item");
    store
        .update_item(
            item.number,
            ItemUpdate {
                status: Some(ItemStatus::NeedsYou),
                question: Some(ItemQuestion {
                    ask: "Ship v1.2 now?".to_owned(),
                    options: vec!["Ship now".to_owned(), "Hold".to_owned()],
                    recommended: Some(0),
                }),
                ..Default::default()
            },
            ItemActor::Bot,
            1_002,
        )
        .expect("mark needs_you");
    drop(store);

    let summaries = load_bot_summaries_in(dir.path(), 1_005).expect("list summaries");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].needs_you_count, 1);

    // Stale question or stale version must be rejected before transitioning.
    let stale_err = answer_item_in(
        dir.path(),
        &bot_slug,
        item.number,
        "Ship now",
        Some(2),
        Some("Wrong older question?"),
        1_009,
    );
    assert!(matches!(stale_err, Err(BotError::Conflict(_))));

    let (after_answer, delivered_live) = answer_item_in(
        dir.path(),
        &bot_slug,
        item.number,
        "Ship now",
        Some(2),
        Some("Ship v1.2 now?"),
        1_010,
    )
    .expect("answer");
    assert!(!delivered_live);
    let answered = after_answer
        .items
        .iter()
        .find(|i| i.number == item.number)
        .expect("item present");
    assert_eq!(answered.status, ItemStatus::Working);
    assert!(answered.question.is_none());

    // Offline answer is durably queued for background/Home Chat delivery.
    let queued = home
        .store()
        .expect("store")
        .list_pending_deliveries(10)
        .expect("deliveries");
    assert_eq!(queued.len(), 1);
    assert!(queued[0].prompt.contains("Ship now"));

    // Re-answering an already-working item is rejected.
    let duplicate = answer_item_in(
        dir.path(),
        &bot_slug,
        item.number,
        "Hold",
        Some(2),
        None,
        1_011,
    );
    assert!(matches!(duplicate, Err(BotError::Conflict(_))));

    let after_add = add_item_in(dir.path(), &bot_slug, "Check changelog", 1_015).expect("add item");
    assert!(
        after_add
            .items
            .iter()
            .any(|i| i.title == "Check changelog" && i.status == ItemStatus::Planned)
    );
}

#[test]
fn worker_suggestions_accept_and_dismiss() {
    let dir = TempDir::new().expect("tempdir");
    let bot_slug = slug("scout");
    let _ = create_bot_in(dir.path(), "Scout", bot_slug.clone(), "claude", None, 1_000)
        .expect("create");
    let home = BotHome::open_in(dir.path(), bot_slug.clone()).expect("open");
    let mut store = home.store().expect("store");
    let s1 = store
        .add_suggestion(
            NewSuggestion {
                title: "Fix flaky CI".to_owned(),
                why: "Failed 3 times".to_owned(),
                ask: "Investigate flaky CI job".to_owned(),
                link: None,
            },
            1_001,
        )
        .expect("s1");
    let s2 = store
        .add_suggestion(
            NewSuggestion {
                title: "Prune branches".to_owned(),
                why: "12 merged branches".to_owned(),
                ask: "Clean up merged branches".to_owned(),
                link: None,
            },
            1_002,
        )
        .expect("s2");
    drop(store);

    let (accepted, detail) = set_suggestion_state_in(
        dir.path(),
        &bot_slug,
        s1.id,
        SuggestionState::Accepted,
        1_010,
    )
    .expect("accept");
    assert_eq!(accepted.state, SuggestionState::Accepted);
    assert_eq!(detail.suggestions.len(), 1);
    assert_eq!(detail.suggestions[0].id, s2.id);

    let (dismissed, detail) = set_suggestion_state_in(
        dir.path(),
        &bot_slug,
        s2.id,
        SuggestionState::Dismissed,
        1_011,
    )
    .expect("dismiss");
    assert_eq!(dismissed.state, SuggestionState::Dismissed);
    assert!(detail.suggestions.is_empty());
}

#[test]
fn worker_soul_and_memory_snapshot_undo_roundtrip() {
    let dir = TempDir::new().expect("tempdir");
    let bot_slug = slug("mem-bot");
    let _ = create_bot_in(
        dir.path(),
        "Mem Bot",
        bot_slug.clone(),
        "claude",
        None,
        1_000,
    )
    .expect("create");

    let d1 = save_soul_in(dir.path(), &bot_slug, "# Custom Soul\n").expect("save soul");
    assert_eq!(d1.soul, "# Custom Soul\n");

    let d2 = save_memory_in(dir.path(), &bot_slug, "- 2026-01-01 Fact A\n", 1_010)
        .expect("save memory 1");
    assert_eq!(d2.memory, "- 2026-01-01 Fact A\n");
    assert_eq!(d2.snapshots.len(), 1);

    let d3 = save_memory_in(dir.path(), &bot_slug, "- 2026-01-02 Fact B\n", 1_020)
        .expect("save memory 2");
    assert_eq!(d3.memory, "- 2026-01-02 Fact B\n");
    assert_eq!(d3.snapshots.len(), 2);

    let restored = undo_memory_in(dir.path(), &bot_slug).expect("undo");
    assert_eq!(restored.memory, "- 2026-01-01 Fact A\n");
    assert_eq!(restored.snapshots.len(), 1);
}

#[test]
fn worker_config_pause_repos_dream_and_look_around_toggles() {
    let dir = TempDir::new().expect("tempdir");
    let bot_slug = slug("cfg-bot");
    let _ = create_bot_in(
        dir.path(),
        "Cfg Bot",
        bot_slug.clone(),
        "claude",
        None,
        1_000,
    )
    .expect("create");

    let updated = update_config_in(dir.path(), &bot_slug, 1_005, |cfg| {
        cfg.paused = true;
        cfg.dream.enabled = false;
        cfg.dream.include_observed_repos = false;
        cfg.look_around.enabled = false;
        add_observed_repo_entry(&mut cfg.observed_repos, "/code/sheprd")
    })
    .expect("update config");

    assert!(updated.config.paused);
    assert!(!updated.config.dream.enabled);
    assert!(!updated.config.dream.include_observed_repos);
    assert!(!updated.config.look_around.enabled);
    assert_eq!(updated.config.observed_repos, vec!["/code/sheprd"]);
}

#[test]
fn worker_triggers_and_waits_toggle_delete_cancel_and_delete_bot() {
    let dir = TempDir::new().expect("tempdir");
    let bot_slug = slug("sched-bot");
    let _ = create_bot_in(
        dir.path(),
        "Sched Bot",
        bot_slug.clone(),
        "claude",
        None,
        1_000,
    )
    .expect("create");

    let home = BotHome::open_in(dir.path(), bot_slug.clone()).expect("open");
    let mut store = home.store().expect("store");
    let trigger = store
        .add_trigger(
            NewTrigger {
                name: "Morning triage".to_owned(),
                schedule: TriggerSchedule::Every {
                    interval: "1h".to_owned(),
                },
                prompt: "Check open PRs".to_owned(),
                precheck: Some("git status --short".to_owned()),
                thread_id: None,
                enabled: true,
            },
            1_001,
        )
        .expect("add trigger");
    let wait = store
        .add_wait(
            NewWait {
                name: "Wait on PR 99".to_owned(),
                kind: WaitKind::Pr {
                    repo: "acme/app".to_owned(),
                    number: 99,
                },
                prompt: "Report CI result".to_owned(),
                item_number: None,
                thread_id: None,
                deadline_at: Some(2_000),
            },
            1_002,
        )
        .expect("add wait");
    let _ = store
        .record_background_run(
            BackgroundRunKind::Dream,
            None,
            1_003,
            Some(1_004),
            true,
            "Merged 2 facts",
        )
        .expect("record run");
    drop(store);

    let loaded = load_bot_detail_in(dir.path(), &bot_slug).expect("load detail");
    assert_eq!(loaded.triggers.len(), 1);
    assert_eq!(loaded.waits.len(), 1);
    assert_eq!(loaded.background_runs.len(), 1);

    let toggled = toggle_trigger_in(dir.path(), &bot_slug, trigger.id, 1_010).expect("toggle");
    assert!(!toggled.triggers[0].enabled);

    let deleted_trig = delete_trigger_in(dir.path(), &bot_slug, trigger.id).expect("delete trig");
    assert!(deleted_trig.triggers.is_empty());

    let canceled_wait = cancel_wait_in(dir.path(), &bot_slug, wait.id).expect("cancel wait");
    assert!(canceled_wait.waits.is_empty());

    delete_bot_in(dir.path(), &bot_slug).expect("delete bot");
    assert!(
        load_bot_summaries_in(dir.path(), 1_020)
            .expect("list")
            .is_empty()
    );
}

#[test]
fn failed_bot_load_keeps_selection_aligned_with_displayed_detail() {
    let mut state = CoordinatorState::default();
    state.apply_list(vec![
        summary("alpha", "Alpha", 0),
        summary("beta", "Beta", 0),
    ]);
    state.apply_detail(sample_detail("alpha", "Alpha", false, 0));
    assert_eq!(state.active_detail_slug(), Some(slug("alpha")));

    // Starting a load for beta must not mutate `selected` before detail loads.
    assert_eq!(
        state.begin_op(PendingOp::LoadingBot(slug("beta"))),
        BeginOutcome::Started
    );
    state.finish_error("permission denied");
    assert_eq!(state.selected, Some(slug("alpha")));
    assert_eq!(state.active_detail_slug(), Some(slug("alpha")));

    // Even if `selected` ever diverged from `detail`, active_detail_slug refuses
    // to target a different bot.
    state.selected = Some(slug("beta"));
    assert_eq!(state.active_detail_slug(), None);
}

#[test]
fn home_chat_mcp_args_model_settings_and_resume_prompt_composition() {
    let bot_slug = slug("release-bot");
    let json =
        bot_mcp_server_json(Path::new("/usr/local/bin/sheprd-acp"), &bot_slug).expect("mcp json");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
    assert_eq!(parsed["name"], "sheprd-bot");
    assert_eq!(parsed["command"], "/usr/local/bin/sheprd-acp");
    assert_eq!(
        parsed["args"],
        serde_json::json!(["bot-mcp", "--bot", "release-bot"])
    );

    let args_fresh = home_chat_extra_args(Path::new("/usr/local/bin/sheprd-acp"), &bot_slug, None)
        .expect("fresh args");
    assert_eq!(args_fresh.len(), 2);
    assert_eq!(args_fresh[0], "--mcp-server");

    let args_resumed = home_chat_extra_args(
        Path::new("/usr/local/bin/sheprd-acp"),
        &bot_slug,
        Some("sess-12345"),
    )
    .expect("resumed args");
    assert_eq!(args_resumed.len(), 4);
    assert_eq!(args_resumed[2], "--load");
    assert_eq!(args_resumed[3], "sess-12345");

    assert!(model_carry_settings(Agent::Claude, "   ").is_none());
    let settings = model_carry_settings(Agent::Claude, "claude-opus-4-6").expect("model settings");
    assert_eq!(settings.agent, "claude");
    assert_eq!(settings.options.len(), 1);
    assert_eq!(settings.options[0].id, "model");
    assert_eq!(
        settings.options[0].value,
        OptionValue::Choice {
            id: "claude-opus-4-6".to_owned()
        }
    );

    let detail = sample_detail("release-bot", "Release Bot", false, 0);
    let delivery = PendingDelivery {
        id: 1,
        kind: "answer".to_owned(),
        item_number: Some(3),
        prompt: "Owner answered item #3: Ship it".to_owned(),
        created_at: 100,
        delivered_at: None,
    };

    // Resumed chat with no pending deliveries or extra prompt sends nothing.
    assert!(compose_home_chat_prompt(&detail, true, &[], None).is_none());

    // Resumed chat with pending delivery sends only the delivery (no duplicate preamble).
    let resumed_prompt =
        compose_home_chat_prompt(&detail, true, std::slice::from_ref(&delivery), None)
            .expect("resumed prompt");
    assert_eq!(resumed_prompt, "Owner answered item #3: Ship it");

    // Fresh chat includes preamble + pending delivery + extra prompt.
    let fresh_prompt = compose_home_chat_prompt(
        &detail,
        false,
        std::slice::from_ref(&delivery),
        Some("Also check CI"),
    )
    .expect("fresh prompt");
    assert!(fresh_prompt.contains("Release Bot"));
    assert!(fresh_prompt.contains("Owner answered item #3: Ship it"));
    assert!(fresh_prompt.contains("Also check CI"));
}
