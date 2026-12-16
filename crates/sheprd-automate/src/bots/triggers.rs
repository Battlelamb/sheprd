//! Evaluation of recurring bot triggers and optional zero-token shell prechecks.

use super::runner::{BotExecutor, configure_process_group, kill_child_tree};
use jiff::{Timestamp, tz::TimeZone};
use sheprd_automation::{ClockTime, Cron, Days, Schedule, Zone, due, parse_duration};
use sheprd_bots::{
    BackgroundRunKind, BotConfig, BotHome, QUIET_MARKER, Store, Trigger, TriggerSchedule,
};
use std::{
    path::Path,
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

/// Maximum wall time allowed for a trigger's shell precheck command.
const PRECHECK_TIMEOUT: Duration = Duration::from_secs(30);
const PRECHECK_POLL: Duration = Duration::from_millis(50);

/// Result of running a trigger's optional shell precheck command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrecheckOutcome {
    /// No precheck configured, or precheck exited with status 0.
    Passed,
    /// Precheck exited non-zero; skip the turn at zero token cost.
    Skipped { code: i32 },
    /// Precheck timed out or could not be launched.
    Failed(String),
}

/// Summary of trigger evaluations during one bot tick.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TriggersTickSummary {
    pub fired: usize,
    pub skipped_precheck: usize,
    pub errors: Vec<String>,
}

/// Evaluate all enabled recurring triggers for one bot at timestamp `now`.
pub fn evaluate_triggers(
    home: &BotHome,
    config: &BotConfig,
    store: &mut Store,
    executor: &dyn BotExecutor,
    now: i64,
) -> TriggersTickSummary {
    let mut summary = TriggersTickSummary::default();
    let triggers = match store.list_triggers() {
        Ok(triggers) => triggers,
        Err(error) => {
            summary.errors.push(format!("list triggers: {error}"));
            return summary;
        }
    };

    for trigger in triggers {
        if !trigger.enabled || !is_trigger_due(&trigger, now) {
            continue;
        }

        let outcome = match trigger.precheck.as_deref().map(str::trim) {
            Some(cmd) if !cmd.is_empty() => run_precheck(cmd, home.path(), PRECHECK_TIMEOUT),
            _ => PrecheckOutcome::Passed,
        };

        match outcome {
            PrecheckOutcome::Passed => {
                let prompt = format!(
                    "[Sheprd scheduled trigger: {}]\n\n{}",
                    trigger.name, trigger.prompt
                );
                match executor.run_prompt(home, config, &prompt) {
                    Ok(reply) => {
                        if let Err(error) = store.mark_trigger_ran(trigger.id, now) {
                            summary
                                .errors
                                .push(format!("mark trigger '{}' ran: {error}", trigger.name));
                            continue;
                        }
                        let note = if reply.trim() == QUIET_MARKER {
                            format!("trigger '{}' completed quietly", trigger.name)
                        } else if let Some((excerpt, _full)) =
                            super::runner::persist_headless_report(
                                home,
                                "trigger",
                                &trigger.name,
                                &reply,
                                now,
                            )
                        {
                            format!("trigger '{}' ran: {excerpt}", trigger.name)
                        } else {
                            format!("trigger '{}' ran", trigger.name)
                        };
                        if let Err(error) = store.record_background_run(
                            BackgroundRunKind::Trigger,
                            Some(&trigger.id.to_string()),
                            now,
                            Some(now),
                            true,
                            &note,
                        ) {
                            summary
                                .errors
                                .push(format!("record trigger '{}': {error}", trigger.name));
                        } else {
                            summary.fired += 1;
                        }
                    }
                    Err(reason) => {
                        let note = format!("trigger '{}' execution failed: {reason}", trigger.name);
                        let _ = store.record_background_run(
                            BackgroundRunKind::Trigger,
                            Some(&trigger.id.to_string()),
                            now,
                            Some(now),
                            false,
                            &note,
                        );
                        summary.errors.push(note);
                    }
                }
            }
            PrecheckOutcome::Skipped { code } => {
                let _ = store.mark_trigger_ran(trigger.id, now);
                let note = format!("trigger '{}' skipped (precheck exit {code})", trigger.name);
                let _ = store.record_background_run(
                    BackgroundRunKind::Trigger,
                    Some(&trigger.id.to_string()),
                    now,
                    Some(now),
                    true,
                    &note,
                );
                summary.skipped_precheck += 1;
            }
            PrecheckOutcome::Failed(reason) => {
                let _ = store.mark_trigger_ran(trigger.id, now);
                let note = format!("trigger '{}' precheck failed: {reason}", trigger.name);
                let _ = store.record_background_run(
                    BackgroundRunKind::Trigger,
                    Some(&trigger.id.to_string()),
                    now,
                    Some(now),
                    false,
                    &note,
                );
                summary.errors.push(note);
            }
        }
    }

    summary
}

/// Convert a [`TriggerSchedule`] into a `sheprd_automation::Schedule` and `TimeZone`.
/// Unknown named time zones are rejected (returns `None`) instead of silently falling back to local time.
pub fn compile_schedule(schedule: &TriggerSchedule) -> Option<(Schedule, TimeZone)> {
    match schedule {
        TriggerSchedule::At { time, days, tz } => {
            let clock = ClockTime::parse(time)?;
            let days = match days.as_deref() {
                Some(raw) if !raw.trim().is_empty() => Days::parse(raw)?,
                _ => Days::ALL,
            };
            let zone = resolve_zone(tz.as_deref())?;
            Some((Schedule::At { time: clock, days }, zone))
        }
        TriggerSchedule::Every { interval } => {
            let dur = parse_duration(interval)?;
            let secs = dur.as_secs();
            if !(60..=30 * 86_400).contains(&secs) {
                return None;
            }
            Some((Schedule::Every { seconds: secs }, TimeZone::system()))
        }
        TriggerSchedule::Cron { expr, tz } => {
            let cron = Cron::parse(expr).ok()?;
            let zone = resolve_zone(tz.as_deref())?;
            Some((Schedule::Cron { cron }, zone))
        }
    }
}

/// Whether `trigger` has a scheduled occurrence due at `now` (Unix seconds).
pub fn is_trigger_due(trigger: &Trigger, now: i64) -> bool {
    if !trigger.enabled {
        return false;
    }
    let Some((schedule, zone)) = compile_schedule(&trigger.schedule) else {
        return false;
    };
    let checked = trigger.last_run_at.unwrap_or(trigger.created_at);
    let Ok(checked_ts) = Timestamp::from_second(checked) else {
        return false;
    };
    let Ok(now_ts) = Timestamp::from_second(now) else {
        return false;
    };
    let anchor = trigger
        .last_run_at
        .and_then(|s| Timestamp::from_second(s).ok());
    due(&schedule, &zone, checked_ts, anchor, now_ts).is_some()
}

/// Execute a validated read-only precheck command chain directly (never invoking
/// `sh -c` or `cmd /C`), running each step in its own process group under a shared
/// bounded timeout and killing the full process tree on timeout or wait error.
pub fn run_precheck(cmd: &str, cwd: &Path, timeout: Duration) -> PrecheckOutcome {
    use sheprd_bots::look_around::{ChainOp, parse_read_only_command};

    let steps = match parse_read_only_command(cmd) {
        Ok(steps) => steps,
        Err(reason) => {
            return PrecheckOutcome::Failed(format!("rejected by read-only policy: {reason}"));
        }
    };

    let deadline = Instant::now() + timeout;
    let mut last_code: i32 = 0;

    for step in steps {
        let should_run = match step.op {
            None | Some(ChainOp::Seq) => true,
            Some(ChainOp::And) => last_code == 0,
            Some(ChainOp::Or) => last_code != 0,
        };
        if !should_run {
            continue;
        }
        let Some((program, args)) = step.argv.split_first() else {
            return PrecheckOutcome::Failed("empty command step".to_owned());
        };
        let mut command = sheprd_client::new_command(program);
        command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_process_group(&mut command);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return PrecheckOutcome::Failed(format!("spawn failed: {error}")),
        };

        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        kill_child_tree(&mut child);
                        break Err("timed out".to_owned());
                    }
                    thread::sleep(PRECHECK_POLL);
                }
                Err(error) => {
                    kill_child_tree(&mut child);
                    break Err(format!("wait failed: {error}"));
                }
            }
        };

        match status {
            Ok(status) => {
                last_code = if status.success() {
                    0
                } else {
                    status.code().unwrap_or(1)
                };
            }
            Err(reason) => return PrecheckOutcome::Failed(reason),
        }
    }

    if last_code == 0 {
        PrecheckOutcome::Passed
    } else {
        PrecheckOutcome::Skipped { code: last_code }
    }
}

fn resolve_zone(tz: Option<&str>) -> Option<TimeZone> {
    match tz.map(str::trim).filter(|s| !s.is_empty()) {
        None => Some(Zone::Local.time_zone()),
        Some(raw) => Zone::named(raw).map(|z| z.time_zone()),
    }
}
