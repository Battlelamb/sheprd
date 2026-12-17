//! Coordinator bot scheduler in `sheprd-automate`: scans `~/.config/sheprd/bots`
//! on a bounded background worker thread so the daemon's main loop never blocks,
//! delivers queued owner answers, fires due `wait_at` and `wait_pr` waits,
//! evaluates recurring triggers with zero-token shell prechecks, runs tool-free
//! nightly dreaming (with redacted `sheprd-traces` prompts), and runs read-only
//! proactive look-around passes.

pub mod cli;
pub mod runner;
pub mod traces;
pub mod triggers;
pub mod waits;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod runner_tests;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

use crate::logbook::Logbook;
use jiff::Timestamp;
use runner::{BotExecutor, LiveBotExecutor};
use serde::Serialize;
use sheprd_bots::{
    BackgroundRun, BackgroundRunKind, BotHome, Error as BotError, default_bots_root, dream,
    look_around,
    memory_lines::{count_facts, fingerprint},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

/// Minimum seconds between bot sweeps dispatched from the daemon's 2-second loop.
const BOT_TICK_INTERVAL_SECS: i64 = 10;
/// Minimum seconds between live GitHub polls for active `wait_pr` waits.
const BOT_PR_POLL_INTERVAL_SECS: i64 = 60;
/// Maximum redacted workspace prompts included per dream run.
const MAX_DREAM_WORKSPACE_SNIPPETS: usize = 40;
/// Maximum queued owner answers drained per bot per sweep.
const MAX_PENDING_DELIVERIES: usize = 20;

/// Per-daemon non-blocking scheduler for coordinator bots.
///
/// At most one background sweep runs at a time; `tick` returns immediately so
/// shell prechecks, GitHub polls, trace scans, and agent turns never stall the
/// daemon's heartbeat or request handling.
#[derive(Debug)]
pub struct BotScheduler {
    next_tick: i64,
    next_pr_poll: i64,
    in_flight: Arc<AtomicBool>,
    done_tx: mpsc::Sender<BotTickReport>,
    done_rx: mpsc::Receiver<BotTickReport>,
}

impl Default for BotScheduler {
    fn default() -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        Self {
            next_tick: 0,
            next_pr_poll: 0,
            in_flight: Arc::new(AtomicBool::new(false)),
            done_tx,
            done_rx,
        }
    }
}

struct InFlightGuard(Arc<AtomicBool>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Aggregated counters returned by one bot scheduler sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BotTickReport {
    pub bots_scanned: usize,
    pub deliveries_sent: usize,
    pub waits_at_fired: usize,
    pub waits_pr_fired: usize,
    pub waits_pr_baselined: usize,
    pub triggers_fired: usize,
    pub triggers_skipped_precheck: usize,
    pub dreams_recorded: usize,
    pub look_arounds_recorded: usize,
    pub errors: Vec<String>,
}

/// Detailed status snapshot for one coordinator bot (used by CLI text & `--json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BotStatusReport {
    pub slug: String,
    pub name: String,
    pub paused: bool,
    pub observed_repos: Vec<String>,
    pub open_items: usize,
    pub needs_you: usize,
    pub active_waits: usize,
    pub enabled_triggers: usize,
    pub total_triggers: usize,
    pub memory_facts: usize,
    pub dream_enabled: bool,
    pub dream_due: bool,
    pub dream_last_run_at: Option<i64>,
    pub look_around_enabled: bool,
    pub look_around_due: bool,
    pub look_around_last_run_at: Option<i64>,
    pub recent_runs: Vec<BackgroundRun>,
}

/// Summary returned by manual `dream-now` and `look-now` commands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BotActionSummary {
    pub slug: String,
    pub action: String,
    pub run_id: i64,
    pub prompt_bytes: usize,
    pub workspace_snippets: usize,
    pub summary: String,
}

impl BotScheduler {
    /// Non-blocking daemon tick: logs any completed background sweep and spawns
    /// at most one bounded worker thread when the next sweep is due.
    pub fn tick(&mut self, paused_all: bool, gh: Option<&Path>, log: &Logbook, now: i64) {
        while let Ok(report) = self.done_rx.try_recv() {
            log_tick_report(log, &report);
        }
        if paused_all || now < self.next_tick {
            return;
        }
        if self
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.next_tick = now + BOT_TICK_INTERVAL_SECS;

        let poll_prs = now >= self.next_pr_poll;
        if poll_prs {
            self.next_pr_poll = now + BOT_PR_POLL_INTERVAL_SECS;
        }

        let root = match default_bots_root() {
            Ok(root) => root,
            Err(error) => {
                self.in_flight.store(false, Ordering::Release);
                log.warn(format!("bots: {error}"));
                return;
            }
        };

        let gh_owned: Option<PathBuf> = gh.map(Path::to_path_buf);
        let in_flight = Arc::clone(&self.in_flight);
        let tx = self.done_tx.clone();
        if let Err(error) = thread::Builder::new()
            .name("sheprd-automate-bots".to_owned())
            .spawn(move || {
                let _guard = InFlightGuard(in_flight);
                let report = tick_bots_with(
                    &root,
                    None,
                    gh_owned.as_deref(),
                    poll_prs,
                    now,
                    &LiveBotExecutor,
                );
                let _ = tx.send(report);
            })
        {
            self.in_flight.store(false, Ordering::Release);
            log.warn(format!("bots: spawn worker failed: {error}"));
        }
    }
}

fn log_tick_report(log: &Logbook, report: &BotTickReport) {
    for err in &report.errors {
        log.warn(format!("bots: {err}"));
    }
    let events = report.deliveries_sent
        + report.waits_at_fired
        + report.waits_pr_fired
        + report.triggers_fired
        + report.dreams_recorded
        + report.look_arounds_recorded;
    if events > 0 {
        log.info(format!(
            "bots: delivered {}, fired {} wait_at, {} wait_pr, {} trigger, {} dream, {} look-around",
            report.deliveries_sent,
            report.waits_at_fired,
            report.waits_pr_fired,
            report.triggers_fired,
            report.dreams_recorded,
            report.look_arounds_recorded,
        ));
    }
}

/// Scan every coordinator bot inside `bots_root` using an injected [`BotExecutor`].
pub fn tick_bots_with(
    bots_root: &Path,
    traces_db: Option<&Path>,
    gh: Option<&Path>,
    poll_prs: bool,
    now: i64,
    executor: &dyn BotExecutor,
) -> BotTickReport {
    let mut report = BotTickReport::default();
    let homes = match BotHome::list_in(bots_root) {
        Ok(homes) => homes,
        Err(error) => {
            report.errors.push(format!("scan bots: {error}"));
            return report;
        }
    };

    for home in homes {
        report.bots_scanned += 1;
        let config = match home.read_config() {
            Ok(config) => config,
            Err(error) => {
                report
                    .errors
                    .push(format!("bot '{}': read config: {error}", home.slug()));
                continue;
            }
        };
        if config.paused {
            continue;
        }

        let mut store = match home.store() {
            Ok(store) => store,
            Err(error) => {
                report
                    .errors
                    .push(format!("bot '{}': open store: {error}", home.slug()));
                continue;
            }
        };

        // 1. Drain any pending owner answers queued for this bot using an atomic
        //    recoverable claim so overlapping senders never dispatch twice.
        for _ in 0..MAX_PENDING_DELIVERIES {
            let delivery = match store.claim_next_pending_delivery(now) {
                Ok(Some(delivery)) => delivery,
                Ok(None) => break,
                Err(err) => {
                    report
                        .errors
                        .push(format!("bot '{}': claim delivery: {err}", home.slug()));
                    break;
                }
            };
            match executor.run_prompt(&home, &config, &delivery.prompt) {
                Ok(reply) => {
                    let label = delivery
                        .item_number
                        .map(|n| format!("item #{n}"))
                        .unwrap_or_else(|| format!("delivery #{}", delivery.id));
                    if let Some((excerpt, full_report)) =
                        runner::persist_headless_report(&home, &delivery.kind, &label, &reply, now)
                    {
                        let run_kind = if delivery.kind == "suggestion" {
                            BackgroundRunKind::LookAround
                        } else {
                            BackgroundRunKind::Wait
                        };
                        let summary = format!("{} ({label}): {excerpt}", delivery.kind);
                        let _ = store.record_background_run(
                            run_kind,
                            Some(&delivery.id.to_string()),
                            now,
                            Some(now),
                            true,
                            &summary,
                        );
                        if let Some(item_number) = delivery.item_number {
                            let _ = store.comment_item(
                                item_number,
                                sheprd_bots::ItemActor::Bot,
                                &full_report,
                                now,
                            );
                        }
                    }
                    if let Err(err) = store.mark_delivery_sent(delivery.id, now) {
                        report
                            .errors
                            .push(format!("bot '{}': mark delivery: {err}", home.slug()));
                    } else {
                        report.deliveries_sent += 1;
                    }
                }
                Err(err) => {
                    let _ = store.release_delivery_claim(delivery.id);
                    report.errors.push(format!(
                        "bot '{}': deliver pending #{}: {err}",
                        home.slug(),
                        delivery.id
                    ));
                    break;
                }
            }
        }

        // 2. Evaluate due one-shot waits.
        let wait_summary =
            waits::evaluate_waits(&home, &config, &mut store, executor, gh, poll_prs, now);
        report.waits_at_fired += wait_summary.fired_at;
        report.waits_pr_fired += wait_summary.fired_pr;
        report.waits_pr_baselined += wait_summary.baselined_pr;
        for err in wait_summary.errors {
            report.errors.push(format!("bot '{}': {err}", home.slug()));
        }

        // 3. Evaluate due recurring triggers.
        let trig_summary = triggers::evaluate_triggers(&home, &config, &mut store, executor, now);
        report.triggers_fired += trig_summary.fired;
        report.triggers_skipped_precheck += trig_summary.skipped_precheck;
        for err in trig_summary.errors {
            report.errors.push(format!("bot '{}': {err}", home.slug()));
        }

        drop(store);

        // 4. Run nightly dreaming if due.
        if dream::is_dream_due(&config.dream, &config.slug, now) {
            match run_dream_for_bot_with(&home, traces_db, now, executor) {
                Ok(_) => report.dreams_recorded += 1,
                Err(error) => report
                    .errors
                    .push(format!("bot '{}': dream: {error}", home.slug())),
            }
        }

        // 5. Run proactive read-only look-around if due.
        if look_around::is_look_around_due(&config.look_around, now) {
            match run_look_around_for_bot_with(&home, now, executor) {
                Ok(_) => report.look_arounds_recorded += 1,
                Err(error) => report
                    .errors
                    .push(format!("bot '{}': look-around: {error}", home.slug())),
            }
        }
    }

    report
}

/// Build a status snapshot for one bot home at `now`.
pub fn collect_bot_status(home: &BotHome, now: i64) -> sheprd_bots::Result<BotStatusReport> {
    let config = home.read_config()?;
    let memory = home.read_memory()?;
    let store = home.store()?;
    let open_items = store.list_items(false, 200)?.len();
    let needs_you = store.needs_you_count(now)?;
    let active_waits = store.list_waits(true)?.len();
    let triggers = store.list_triggers()?;
    let enabled_triggers = triggers.iter().filter(|t| t.enabled).count();
    let recent_runs = store.recent_background_runs(None, 10)?;

    Ok(BotStatusReport {
        slug: config.slug.as_str().to_owned(),
        name: config.name.clone(),
        paused: config.paused,
        observed_repos: config.observed_repos.clone(),
        open_items,
        needs_you,
        active_waits,
        enabled_triggers,
        total_triggers: triggers.len(),
        memory_facts: count_facts(&memory),
        dream_enabled: config.dream.enabled,
        dream_due: dream::is_dream_due(&config.dream, &config.slug, now),
        dream_last_run_at: config.dream.last_run_at,
        look_around_enabled: config.look_around.enabled,
        look_around_due: look_around::is_look_around_due(&config.look_around, now),
        look_around_last_run_at: config.look_around.last_run_at,
        recent_runs,
    })
}

/// Execute a tool-free dreaming pass: collect redacted workspace prompts, invoke
/// `executor.run_dream`, validate and apply the resulting draft to `MEMORY.md`,
/// and atomically advance only `dream.last_run_at` / `dream.last_through_at` via
/// locked [`BotHome::update_config`].
pub fn run_dream_for_bot_with(
    home: &BotHome,
    traces_db: Option<&Path>,
    now: i64,
    executor: &dyn BotExecutor,
) -> sheprd_bots::Result<BotActionSummary> {
    let config = home.read_config()?;
    let memory = home.read_memory()?;
    let before_fp = fingerprint(&memory);
    let topics = home.list_topics()?;
    let archive = home.read_archive()?;

    let bot_chats = match traces_db {
        Some(path) => traces::collect_bot_chats_from_path(
            path,
            home.path(),
            config.dream.last_through_at,
            MAX_DREAM_WORKSPACE_SNIPPETS,
        ),
        None => traces::collect_default_bot_chats(
            home.path(),
            config.dream.last_through_at,
            MAX_DREAM_WORKSPACE_SNIPPETS,
        ),
    };

    let collected = if config.dream.include_observed_repos {
        match traces_db {
            Some(path) => traces::collect_workspace_snippets_from_path(
                path,
                &config.observed_repos,
                config.dream.last_through_at,
                MAX_DREAM_WORKSPACE_SNIPPETS,
            ),
            None => traces::collect_default_workspace_snippets(
                &config.observed_repos,
                config.dream.last_through_at,
                MAX_DREAM_WORKSPACE_SNIPPETS,
            ),
        }
    } else {
        traces::TraceCollection::default()
    };

    let today = format_utc_date(now);
    let prompt = dream::build_dream_prompt(
        &config.name,
        &today,
        &memory,
        &topics,
        &archive,
        &bot_chats.chats,
        &collected.snippets,
    );

    let reply = match executor.run_dream(home, &config, &prompt) {
        Ok(reply) => reply,
        Err(reason) => {
            let mut store = home.store()?;
            let _ = store.record_background_run(
                BackgroundRunKind::Dream,
                None,
                now,
                Some(now),
                false,
                &format!("dream execution failed: {reason}"),
            );
            return Err(BotError::DreamRefused(reason));
        }
    };

    let Some(draft) = dream::parse_dream_draft(&reply) else {
        let mut store = home.store()?;
        let _ = store.record_background_run(
            BackgroundRunKind::Dream,
            None,
            now,
            Some(now),
            false,
            "dream reply contained no valid MEMORY.md block",
        );
        return Err(BotError::DreamRefused(
            "dream reply contained no valid MEMORY.md block".to_owned(),
        ));
    };

    let applied = match dream::validate_and_apply_dream(home, &memory, &before_fp, &draft, now) {
        Ok(applied) => applied,
        Err(err) => {
            let mut store = home.store()?;
            let _ = store.record_background_run(
                BackgroundRunKind::Dream,
                None,
                now,
                Some(now),
                false,
                &format!("dream refused: {err}"),
            );
            return Err(err);
        }
    };

    let summary = if applied.changed {
        format!(
            "dream applied: +{} learned, -{} removed, {} filed, {} skipped ({} workspace snippet(s))",
            applied.learned,
            applied.removed,
            applied.filed,
            applied.skipped_unsafe,
            collected.snippets.len()
        )
    } else {
        format!(
            "dream completed: MEMORY.md unchanged ({} workspace snippet(s))",
            collected.snippets.len()
        )
    };

    let mut store = home.store()?;
    let run_id = store.record_background_run(
        BackgroundRunKind::Dream,
        None,
        now,
        Some(now),
        true,
        &summary,
    )?;

    // Only advance `last_through_at` to the earliest capped watermark when either
    // Home Chat or workspace traces hit the cap, so unread turns are never skipped.
    let capped_watermarks = [
        bot_chats
            .reached_cap
            .then_some(bot_chats.advanced_through_at)
            .flatten(),
        collected
            .reached_cap
            .then_some(collected.advanced_through_at)
            .flatten(),
    ]
    .into_iter()
    .flatten()
    .min();
    let next_through = if bot_chats.reached_cap || collected.reached_cap {
        capped_watermarks.or(config.dream.last_through_at)
    } else {
        Some(now)
    };
    home.update_config(|cfg| {
        cfg.dream.last_run_at = Some(now);
        cfg.dream.last_through_at = next_through;
        cfg.updated_at = now;
        Ok(())
    })?;

    Ok(BotActionSummary {
        slug: config.slug.as_str().to_owned(),
        action: "dream".to_owned(),
        run_id,
        prompt_bytes: prompt.len(),
        workspace_snippets: collected.snippets.len(),
        summary,
    })
}

/// Execute a read-only proactive look-around pass and advance
/// `look_around.last_run_at` only after the run succeeds, under [`BotHome::update_config`].
pub fn run_look_around_for_bot_with(
    home: &BotHome,
    now: i64,
    executor: &dyn BotExecutor,
) -> sheprd_bots::Result<BotActionSummary> {
    let config = home.read_config()?;
    let mut store = home.store()?;
    let open_items = store.list_items(false, 100)?;
    let history = store.suggestion_history(20)?;

    let prompt = look_around::build_look_around_prompt(
        &config.look_around.focus,
        &config.observed_repos,
        &open_items,
        &history,
    );

    if let Err(reason) = executor.run_look_around(home, &config, &prompt) {
        let _ = store.record_background_run(
            BackgroundRunKind::LookAround,
            None,
            now,
            Some(now),
            false,
            &format!("look-around failed: {reason}"),
        );
        return Err(BotError::InvalidInput(format!(
            "look-around failed: {reason}"
        )));
    }

    let summary = format!(
        "look-around completed: {} repo(s), {} open item(s)",
        config.observed_repos.len(),
        open_items.len()
    );

    let run_id = store.record_background_run(
        BackgroundRunKind::LookAround,
        None,
        now,
        Some(now),
        true,
        &summary,
    )?;

    home.update_config(|cfg| {
        cfg.look_around.last_run_at = Some(now);
        cfg.updated_at = now;
        Ok(())
    })?;

    Ok(BotActionSummary {
        slug: config.slug.as_str().to_owned(),
        action: "look_around".to_owned(),
        run_id,
        prompt_bytes: prompt.len(),
        workspace_snippets: 0,
        summary,
    })
}

fn format_utc_date(epoch_secs: i64) -> String {
    Timestamp::from_second(epoch_secs)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .strftime("%Y-%m-%d")
        .to_string()
}
