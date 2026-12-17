//! CLI subcommands under `sheprd-automate bot <list|status|waits|triggers|dream-now|look-now> [--json]`.

use super::{
    BotActionSummary, BotStatusReport, collect_bot_status, run_dream_for_bot_with,
    run_look_around_for_bot_with,
    runner::{BotExecutor, LiveBotExecutor},
};
use crate::runner;
use serde::Serialize;
use sheprd_bots::{BotHome, BotSlug, Trigger, Wait, default_bots_root};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const BOT_HELP: &str = "\
Usage: sheprd-automate bot <COMMAND> [ARGS] [--json]

Commands:
  list                  List coordinator bots and their high-level counts
  status [slug]         Show detailed status for one bot or all bots
  waits [slug] [--all]  List active (or all) one-shot waits
  triggers [slug]       List recurring triggers
  dream-now <slug>      Run nightly dreaming preparation immediately for a bot
  look-now <slug>       Run read-only look-around preparation immediately for a bot
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotCommand {
    Help,
    List {
        json: bool,
    },
    Status {
        slug: Option<String>,
        json: bool,
    },
    Waits {
        slug: Option<String>,
        all: bool,
        json: bool,
    },
    Triggers {
        slug: Option<String>,
        json: bool,
    },
    DreamNow {
        slug: String,
        json: bool,
    },
    LookNow {
        slug: String,
        json: bool,
    },
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum CliError {
    #[error("missing bot subcommand; try `sheprd-automate bot --help`")]
    MissingSubcommand,
    #[error("missing required argument `{0}`")]
    MissingArg(&'static str),
    #[error("unknown bot subcommand `{0}`; try `sheprd-automate bot --help`")]
    UnknownSubcommand(String),
    #[error("unexpected argument `{0}`")]
    Unexpected(String),
}

/// Parse arguments after `sheprd-automate bot`.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<BotCommand, CliError> {
    let mut iter = args.into_iter();
    let Some(first) = iter.next() else {
        return Err(CliError::MissingSubcommand);
    };
    let sub = first.to_string_lossy().into_owned();
    if matches!(sub.as_str(), "help" | "-h" | "--help") {
        return Ok(BotCommand::Help);
    }

    let mut json = false;
    let mut all = false;
    let mut positionals: Vec<String> = Vec::new();

    for arg in iter {
        let text = arg.to_string_lossy().into_owned();
        match text.as_str() {
            "--json" => json = true,
            "--all" if sub == "waits" => all = true,
            flag if flag.starts_with('-') => return Err(CliError::Unexpected(text)),
            _ => positionals.push(text),
        }
    }

    match sub.as_str() {
        "list" => {
            if let Some(extra) = positionals.into_iter().next() {
                return Err(CliError::Unexpected(extra));
            }
            Ok(BotCommand::List { json })
        }
        "status" => Ok(BotCommand::Status {
            slug: take_opt(&mut positionals)?,
            json,
        }),
        "waits" => Ok(BotCommand::Waits {
            slug: take_opt(&mut positionals)?,
            all,
            json,
        }),
        "triggers" => Ok(BotCommand::Triggers {
            slug: take_opt(&mut positionals)?,
            json,
        }),
        "dream-now" => Ok(BotCommand::DreamNow {
            slug: take_req(&mut positionals, "slug")?,
            json,
        }),
        "look-now" => Ok(BotCommand::LookNow {
            slug: take_req(&mut positionals, "slug")?,
            json,
        }),
        _ => Err(CliError::UnknownSubcommand(sub)),
    }
}

fn take_opt(positionals: &mut Vec<String>) -> Result<Option<String>, CliError> {
    if positionals.len() > 1 {
        return Err(CliError::Unexpected(positionals.remove(1)));
    }
    Ok(positionals.pop())
}

fn take_req(positionals: &mut Vec<String>, name: &'static str) -> Result<String, CliError> {
    if positionals.len() > 1 {
        return Err(CliError::Unexpected(positionals.remove(1)));
    }
    positionals.pop().ok_or(CliError::MissingArg(name))
}

/// Entry point called from `main.rs` when the first CLI word is `bot`.
pub fn run_args(
    args: impl IntoIterator<Item = OsString>,
    out: &mut impl Write,
) -> io::Result<ExitCode> {
    let command = match parse(args) {
        Ok(cmd) => cmd,
        Err(error) => {
            let _ = writeln!(io::stderr(), "sheprd-automate bot: {error}");
            return Ok(ExitCode::from(2));
        }
    };
    let root = match default_bots_root() {
        Ok(root) => root,
        Err(error) => {
            let _ = writeln!(io::stderr(), "sheprd-automate bot: {error}");
            return Ok(ExitCode::FAILURE);
        }
    };
    run_in(&command, &root, None, runner::now(), out)
}

#[derive(Serialize)]
struct BotWaitRow {
    bot: String,
    wait: Wait,
}

#[derive(Serialize)]
struct BotTriggerRow {
    bot: String,
    trigger: Trigger,
}

/// Execute a parsed [`BotCommand`] against an explicit bots root and clock.
pub fn run_in(
    command: &BotCommand,
    bots_root: &Path,
    traces_db: Option<&Path>,
    now: i64,
    out: &mut impl Write,
) -> io::Result<ExitCode> {
    run_in_with(command, bots_root, traces_db, now, &LiveBotExecutor, out)
}

/// Execute a parsed [`BotCommand`] with an injected [`BotExecutor`].
pub fn run_in_with(
    command: &BotCommand,
    bots_root: &Path,
    traces_db: Option<&Path>,
    now: i64,
    executor: &dyn BotExecutor,
    out: &mut impl Write,
) -> io::Result<ExitCode> {
    match command {
        BotCommand::Help => {
            out.write_all(BOT_HELP.as_bytes())?;
            Ok(ExitCode::SUCCESS)
        }
        BotCommand::List { json } => {
            let reports = match load_reports(bots_root, None, now) {
                Ok(reports) => reports,
                Err(error) => return fail(error),
            };
            if *json {
                write_json(out, &reports)?;
            } else if reports.is_empty() {
                writeln!(out, "No coordinator bots found.")?;
            } else {
                for r in &reports {
                    let state = if r.paused { "paused" } else { "active" };
                    writeln!(
                        out,
                        "{}\t{}\t{}\titems:{} needs_you:{} waits:{} triggers:{}",
                        r.slug,
                        r.name,
                        state,
                        r.open_items,
                        r.needs_you,
                        r.active_waits,
                        r.enabled_triggers
                    )?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        BotCommand::Status { slug, json } => {
            let reports = match load_reports(bots_root, slug.as_deref(), now) {
                Ok(reports) => reports,
                Err(error) => return fail(error),
            };
            if *json {
                if slug.is_some()
                    && let Some(single) = reports.first()
                {
                    write_json(out, single)?;
                } else {
                    write_json(out, &reports)?;
                }
            } else if reports.is_empty() {
                writeln!(out, "No coordinator bots found.")?;
            } else {
                for r in &reports {
                    write_status_text(out, r)?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        BotCommand::Waits { slug, all, json } => {
            let homes = match select_homes(bots_root, slug.as_deref()) {
                Ok(homes) => homes,
                Err(error) => return fail(error),
            };
            let mut rows = Vec::new();
            for home in homes {
                let store = match home.store() {
                    Ok(store) => store,
                    Err(error) => return fail(error),
                };
                let waits = match store.list_waits(!*all) {
                    Ok(waits) => waits,
                    Err(error) => return fail(error),
                };
                for wait in waits {
                    rows.push(BotWaitRow {
                        bot: home.slug().as_str().to_owned(),
                        wait,
                    });
                }
            }
            if *json {
                write_json(out, &rows)?;
            } else if rows.is_empty() {
                writeln!(out, "No waits.")?;
            } else {
                for row in &rows {
                    writeln!(
                        out,
                        "{}\t{}\t{}\t{}",
                        row.bot,
                        row.wait.id,
                        row.wait.state.as_str(),
                        row.wait.name
                    )?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        BotCommand::Triggers { slug, json } => {
            let homes = match select_homes(bots_root, slug.as_deref()) {
                Ok(homes) => homes,
                Err(error) => return fail(error),
            };
            let mut rows = Vec::new();
            for home in homes {
                let store = match home.store() {
                    Ok(store) => store,
                    Err(error) => return fail(error),
                };
                let triggers = match store.list_triggers() {
                    Ok(triggers) => triggers,
                    Err(error) => return fail(error),
                };
                for trigger in triggers {
                    rows.push(BotTriggerRow {
                        bot: home.slug().as_str().to_owned(),
                        trigger,
                    });
                }
            }
            if *json {
                write_json(out, &rows)?;
            } else if rows.is_empty() {
                writeln!(out, "No triggers.")?;
            } else {
                for row in &rows {
                    let state = if row.trigger.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    };
                    writeln!(out, "{}\t{}\t{}", row.bot, state, row.trigger.name)?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        BotCommand::DreamNow { slug, json } => {
            let home = match open_bot(bots_root, slug) {
                Ok(home) => home,
                Err(error) => return fail(error),
            };
            let summary = match run_dream_for_bot_with(&home, traces_db, now, executor) {
                Ok(summary) => summary,
                Err(error) => return fail(error),
            };
            write_action(out, &summary, *json)?;
            Ok(ExitCode::SUCCESS)
        }
        BotCommand::LookNow { slug, json } => {
            let home = match open_bot(bots_root, slug) {
                Ok(home) => home,
                Err(error) => return fail(error),
            };
            let summary = match run_look_around_for_bot_with(&home, now, executor) {
                Ok(summary) => summary,
                Err(error) => return fail(error),
            };
            write_action(out, &summary, *json)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn select_homes(bots_root: &Path, slug: Option<&str>) -> sheprd_bots::Result<Vec<BotHome>> {
    match slug {
        Some(raw) => Ok(vec![open_bot(bots_root, raw)?]),
        None => BotHome::list_in(bots_root),
    }
}

fn open_bot(bots_root: &Path, raw_slug: &str) -> sheprd_bots::Result<BotHome> {
    let slug = BotSlug::parse(raw_slug)?;
    BotHome::open_in(bots_root, slug)
}

fn load_reports(
    bots_root: &Path,
    slug: Option<&str>,
    now: i64,
) -> sheprd_bots::Result<Vec<BotStatusReport>> {
    let homes = select_homes(bots_root, slug)?;
    let mut reports = Vec::with_capacity(homes.len());
    for home in homes {
        reports.push(collect_bot_status(&home, now)?);
    }
    Ok(reports)
}

fn write_status_text(out: &mut impl Write, report: &BotStatusReport) -> io::Result<()> {
    let state = if report.paused { "paused" } else { "active" };
    writeln!(out, "{} ({}) [{}]", report.name, report.slug, state)?;
    writeln!(
        out,
        "  items: {} open ({} needs you), waits: {} active, triggers: {}/{} enabled",
        report.open_items,
        report.needs_you,
        report.active_waits,
        report.enabled_triggers,
        report.total_triggers
    )?;
    writeln!(
        out,
        "  dream: {} (due: {}), look-around: {} (due: {})",
        if report.dream_enabled { "on" } else { "off" },
        report.dream_due,
        if report.look_around_enabled {
            "on"
        } else {
            "off"
        },
        report.look_around_due
    )?;
    Ok(())
}

fn write_action(out: &mut impl Write, summary: &BotActionSummary, json: bool) -> io::Result<()> {
    if json {
        write_json(out, summary)
    } else {
        writeln!(
            out,
            "{} ({}): {}",
            summary.slug, summary.action, summary.summary
        )
    }
}

fn write_json(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, value).map_err(io::Error::other)?;
    writeln!(out)
}

fn fail(error: impl std::fmt::Display) -> io::Result<ExitCode> {
    let _ = writeln!(io::stderr(), "sheprd-automate bot: {error}");
    Ok(ExitCode::FAILURE)
}
