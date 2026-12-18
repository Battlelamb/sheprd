//! Offline rewind. Never truncate a provider session or replay a prompt.
//! The original thread stays readable even if the new launch fails.
use crate::cli::{Error, Parsed};
use anyhow::{Context, ensure};
use sheprd_chat_protocol::{
    EntryId, EntryKind, continuation, handoff, restore,
    thread::{
        self, Record, ThreadId,
        continuation::{Launch, MAX_QUOTE, Parent},
        file::Contents,
    },
};
use sheprd_vcs::checkpoint::{TurnKey, rewind};
use std::{
    ffi::OsString,
    io::{self, BufRead, IsTerminal, Read, Write},
    path::Path,
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Command {
    thread: ThreadId,
    prompt: EntryId,
    files: bool,
    apply: bool,
}

pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let first = args.next().ok_or(Error::Rewind)?;
    if first == "-h" || first == "--help" {
        return Ok(Parsed::Help);
    }
    let thread = first
        .to_str()
        .and_then(|s| s.parse().ok())
        .ok_or(Error::Rewind)?;
    let prompt = EntryId(
        args.next()
            .and_then(|s| s.to_str()?.parse().ok())
            .ok_or(Error::Rewind)?,
    );
    let mut command = Command {
        thread,
        prompt,
        files: false,
        apply: false,
    };
    for flag in args {
        match flag.to_str() {
            Some("--files") if !command.files => command.files = true,
            Some("--apply") if !command.apply => command.apply = true,
            _ => return Err(Error::UnknownOption(flag)),
        }
    }
    Ok(Parsed::Rewind(command))
}

/// Produce a fresh, reviewable continuation strictly before the prompt.
/// Implementations must neither initiate a turn nor change the source.
trait Rewindable {
    fn before(&self, record: &Record, prompt: EntryId) -> anyhow::Result<Launch>;
}

impl Rewindable for Contents {
    fn before(&self, record: &Record, prompt: EntryId) -> anyhow::Result<Launch> {
        let index = self
            .entries
            .binary_search_by_key(&prompt, |e| e.id)
            .map_err(|_| anyhow::anyhow!("prompt is missing from kept history"))?;
        ensure!(
            matches!(
                self.entries[index].kind,
                EntryKind::User { guest: None, .. }
            ),
            "select a local user prompt"
        );
        ensure!(
            record.thread.segments.len() == 1,
            "provider changed in this thread"
        );
        let agent = record.thread.current().context("missing provider")?.agent;
        let earlier = &self.entries[..index];
        ensure!(
            !self.trimmed.iter().any(|gap| gap.from < prompt),
            "earlier history was trimmed"
        );
        ensure!(
            !earlier
                .iter()
                .any(|e| matches!(e.kind, EntryKind::User { guest: Some(_), .. })),
            "cannot reconstruct a shared conversation"
        );
        let (total, visible) = continuation::excerpt(earlier);
        let handoff = handoff::build(
            &visible,
            handoff::Scope::Full {
                first_prompt: None,
                first_guest: None,
            },
            &[agent],
            MAX_QUOTE - 2048,
        );
        let quote = match handoff {
            Some(h) => {
                ensure!(
                    h.kept == total && h.text.len() <= MAX_QUOTE,
                    "earlier messages exceed the reconstruction limit"
                );
                h.text
            }
            None if total == 0 => "Rewound before the first prompt. No earlier messages.".into(),
            None => anyhow::bail!("cannot reconstruct earlier messages"),
        };
        Ok(Launch {
            fork: None,
            cwd: record.cwd.clone(),
            agent,
            quote,
            parent: visible.last().map(|entry| Parent {
                thread: record.thread.id,
                through: entry.id,
            }),
        })
    }
}

fn source(dir: &Path, cwd: &Path, command: &Command) -> anyhow::Result<(thread::Lock, Launch)> {
    let id = command.thread;
    let lock = thread::Lock::acquire(dir, &id).context("stop the source chat before rewind")?;
    let record = Record::read(&thread::record_path(dir, &id))?;
    ensure!(
        record.thread.id == id && record.cwd == cwd,
        "wrong thread or working directory"
    );
    ensure!(
        continuation::read(dir, id)?.is_none(),
        "thread has a pending or completed move"
    );
    ensure!(
        !crate::session::durable::pending(dir, id)?,
        "review pending or uncertain prompts first"
    );
    let contents = Contents::read(&thread::transcript_path(dir, &id))?;
    Ok((lock, contents.before(&record, command.prompt)?))
}

fn checkout_idle(cwd: &Path) -> anyhow::Result<()> {
    let dir = restore::restore_dir().context("cannot check local chats")?;
    let listing = restore::list(&dir, None);
    ensure!(
        listing.complete()
            && listing.total == listing.records.len()
            && !listing.records.iter().any(|(r, _)| r.cwd.starts_with(cwd)),
        "another chat or a pending restore may use this checkout"
    );
    Ok(())
}

/// Standalone ACP chats may have no daemon restore record. Keep existing
/// writers in this checkout out until the file operation completes.
fn other_threads(dir: &Path, cwd: &Path, source: ThreadId) -> anyhow::Result<Vec<thread::Lock>> {
    let mut locks = Vec::new();
    for (index, file) in std::fs::read_dir(dir)?.enumerate() {
        ensure!(
            index < 32_768,
            "too many thread files to verify this checkout"
        );
        let path = file?.path();
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<ThreadId>().ok())
        else {
            continue;
        };
        if id == source || path != thread::record_path(dir, &id) {
            continue;
        }
        let record = Record::read(&path)?;
        ensure!(record.thread.id == id, "thread identity changed");
        if record.cwd.starts_with(cwd) {
            ensure!(locks.len() < 128, "too many threads in this checkout");
            locks.push(
                thread::Lock::acquire(dir, &id).context("another chat is using this checkout")?,
            );
        }
    }
    Ok(locks)
}

fn confirm() -> anyhow::Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "rewind requires interactive confirmation"
    );
    let challenge = format!("rewind {}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    print!("Type {challenge} to confirm > ");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().lock().take(64).read_line(&mut input)?;
    ensure!(input.trim() == challenge, "rewind cancelled");
    Ok(())
}

pub(crate) fn run(command: Command) -> anyhow::Result<()> {
    let dir = thread::threads_dir().context("no thread directory")?;
    let cwd = std::env::current_dir()?.canonicalize()?;
    let (_lock, launch) = source(&dir, &cwd, &command)?;
    let plan = if command.files {
        checkout_idle(&cwd)?;
        let key = TurnKey {
            chat: uuid::Uuid::parse_str(&command.thread.to_string())?.as_u128(),
            entry: command.prompt.0,
        };
        eprintln!("Checking the linked snapshots and working files…");
        Some(rewind::preview(
            cwd.to_str().context("non-UTF8 checkout")?,
            key,
        )?)
    } else {
        None
    };
    println!(
        "Before prompt {} in {} at {cwd:?}",
        command.prompt.0, command.thread
    );
    println!(
        "Fresh {} chat. Only your next message sends this quoted context.\nOriginal chat retained. No external actions undone or replayed.",
        launch.agent.display_name()
    );
    for line in launch.quote.lines() {
        println!("  {}", line.escape_debug());
    }
    if let Some(plan) = &plan {
        println!(
            "Restore branch {:?} to checkpoint {}. Current files match backup {}. Stop all other writers first.",
            plan.branch(),
            plan.before(),
            plan.backup()
        );
        for line in plan.changes().lines() {
            println!("  {}", line.escape_debug());
        }
    } else {
        println!("Working files stay unchanged.");
    }
    if !command.apply {
        println!("Preview only. Repeat with --apply to confirm.");
        return Ok(());
    }
    confirm()?;
    let child = ThreadId::random();
    launch.write(&dir, child)?;
    if let Some(plan) = plan {
        eprintln!("Rechecking files and restoring the checkpoint…");
        let apply = || -> anyhow::Result<()> {
            checkout_idle(&cwd)?;
            let _others = other_threads(&dir, &cwd, command.thread)?;
            plan.restore()?;
            Ok(())
        };
        if let Err(error) = apply() {
            Launch::discard(&dir, child);
            return Err(error.context("rewind failed. Inspect files before retrying"));
        }
    }
    println!(
        "Start once from this folder with\nsheprd-acp --continuation {child} {}",
        launch.agent.name()
    );
    Ok(())
}

#[cfg(test)]
mod tests;
