//! Coordinator bot scheduler in `sheprd-automate`: scans `~/.config/sheprd/bots`,
//! fires due `wait_at` and `wait_pr` waits, evaluates recurring triggers with
//! zero-token shell prechecks, collects redacted workspace prompts from
//! `sheprd-traces`, and schedules nightly dreaming and proactive look-around.

pub mod cli;
pub mod traces;
pub mod triggers;
pub mod waits;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

use crate::logbook::Logbook;
use jiff::Timestamp;
use serde::Serialize;
use sheprd_bots::{
    BackgroundRun, BackgroundRunKind, BotHome, default_bots_root, dream, look_around,
    memory_lines::count_facts,
};
use std::path::Path;

/// Minimum seconds between bot scans inside the daemon's 2-second loop.
const BOT_TICK_INTERVAL_SECS: i64 = 10;
/// Minimum seconds between live GitHub polls for active `wait_pr` waits.
const BOT_PR_POLL_INTERVAL_SECS: i64 = 60;
/// Maximum redacted workspace prompts included per dream run.
const MAX_DREAM_WORKSPACE_SNIPPETS: usize = 40;

/// Per-daemon scheduler state for coordinator bots.
#[derive(Debug, Default)]
pub struct BotScheduler {
    next_tick: i64,
    next_pr_poll: i64,
}

/// Aggregated counters returned by one bot scheduler sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BotTickReport {
    pub bots_scanned: usize,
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
    /// Run a rate-limited coordinator bot sweep from the daemon loop.
    pub fn tick(&mut self, paused_all: bool, gh: Option<&Path>, log: &Logbook, now: i64) {
        if paused_all || now < self.next_tick {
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
                log.warn(format!("bots: {error}"));
                return;
            }
        };

        let report = tick_bots_in(&root, None, gh, poll_prs, now);
        for err in &report.errors {
            log.warn(format!("bots: {err}"));
        }
        let events = report.waits_at_fired
            + report.waits_pr_fired
            + report.triggers_fired
            + report.dreams_recorded
            + report.look_arounds_recorded;
        if events > 0 {
            log.info(format!(
                "bots: fired {} wait_at, {} wait_pr, {} trigger, {} dream, {} look-around",
                report.waits_at_fired,
                report.waits_pr_fired,
                report.triggers_fired,
                report.dreams_recorded,
                report.look_arounds_recorded,
            ));
        }
    }
}

/// Scan every coordinator bot inside `bots_root`, evaluating waits, triggers,
/// dreaming, and look-around windows at `now` (Unix seconds).
pub fn tick_bots_in(
    bots_root: &Path,
    traces_db: Option<&Path>,
    gh: Option<&Path>,
    poll_prs: bool,
    now: i64,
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

        let wait_summary = waits::evaluate_waits(&mut store, home.path(), gh, poll_prs, now);
        report.waits_at_fired += wait_summary.fired_at;
        report.waits_pr_fired += wait_summary.fired_pr;
        report.waits_pr_baselined += wait_summary.baselined_pr;
        for err in wait_summary.errors {
            report.errors.push(format!("bot '{}': {err}", home.slug()));
        }

        let trig_summary = triggers::evaluate_triggers(&mut store, home.path(), now);
        report.triggers_fired += trig_summary.fired;
        report.triggers_skipped_precheck += trig_summary.skipped_precheck;
        for err in trig_summary.errors {
            report.errors.push(format!("bot '{}': {err}", home.slug()));
        }

        // Release store borrow before dream/look-around helpers reopen/write cleanly.
        drop(store);

        if dream::is_dream_due(&config.dream, &config.slug, now) {
            match run_dream_for_bot(&home, traces_db, now) {
                Ok(_) => report.dreams_recorded += 1,
                Err(error) => report
                    .errors
                    .push(format!("bot '{}': dream: {error}", home.slug())),
            }
        }

        if look_around::is_look_around_due(&config.look_around, now) {
            match run_look_around_for_bot(&home, now) {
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

/// Prepare and record a dreaming run for `home`, collecting redacted workspace
/// prompts from `sheprd-traces` and advancing `last_run_at` / `last_through_at`.
pub fn run_dream_for_bot(
    home: &BotHome,
    traces_db: Option<&Path>,
    now: i64,
) -> sheprd_bots::Result<BotActionSummary> {
    let mut config = home.read_config()?;
    let memory = home.read_memory()?;
    let topics = home.list_topics()?;
    let archive = home.read_archive()?;

    let snippets = if config.dream.include_observed_repos {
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
        Vec::new()
    };

    let today = format_utc_date(now);
    let prompt = dream::build_dream_prompt(
        &config.name,
        &today,
        &memory,
        &topics,
        &archive,
        &[],
        &snippets,
    );

    let facts = count_facts(&memory);
    let summary = format!(
        "dream recorded: {} memory fact(s), {} topic(s), {} workspace snippet(s)",
        facts,
        topics.len(),
        snippets.len()
    );

    let mut store = home.store()?;
    let run_id = store.record_background_run(
        BackgroundRunKind::Dream,
        None,
        now,
        Some(now),
        true,
        &summary,
    )?;

    config.dream.last_run_at = Some(now);
    config.dream.last_through_at = Some(now);
    config.updated_at = now;
    home.write_config(&config)?;

    Ok(BotActionSummary {
        slug: config.slug.as_str().to_owned(),
        action: "dream".to_owned(),
        run_id,
        prompt_bytes: prompt.len(),
        workspace_snippets: snippets.len(),
        summary,
    })
}

/// Prepare and record a read-only look-around run for `home`, advancing
/// `look_around.last_run_at`.
pub fn run_look_around_for_bot(home: &BotHome, now: i64) -> sheprd_bots::Result<BotActionSummary> {
    let mut config = home.read_config()?;
    let mut store = home.store()?;
    let open_items = store.list_items(false, 100)?;
    let history = store.suggestion_history(20)?;

    let prompt = look_around::build_look_around_prompt(
        &config.look_around.focus,
        &config.observed_repos,
        &open_items,
        &history,
    );

    let summary = format!(
        "look-around recorded: {} repo(s), {} open item(s)",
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

    config.look_around.last_run_at = Some(now);
    config.updated_at = now;
    home.write_config(&config)?;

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
