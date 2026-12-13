//! An agent run once on its own: it reads what it is given on its input and
//! answers in a line, for a chat's summary on a phone or a suggested name
//! for a chat, tab, or workspace. Nothing is sent to any chat or terminal,
//! so their sessions, history, and context are untouched.
//!
//! Naming uses a fresh session of the requested agent ([`ask_agent`]).
//!
//! Blocking: run it on a worker thread, never on a UI thread.

mod codex;
mod error;

pub use codex::stdin_args as codex_stdin_args;

pub use error::Error;

use sheprd_chat_protocol::Agent;
use std::{
    ffi::OsString,
    io::{Read, Write},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// How long the agent may take to answer before it is stopped.
pub const WAIT: Duration = Duration::from_secs(90);
/// The longest answer kept, in characters.
pub const MAX_ANSWER_CHARS: usize = 280;
/// The most of the agent's answer read, in bytes; the rest is dropped.
const MAX_OUTPUT_BYTES: u64 = 16 * 1024;
/// How often a running agent is checked for having exited.
const POLL: Duration = Duration::from_millis(100);
/// How long the agent's output may take to close once it has exited.
const DRAIN: Duration = Duration::from_secs(2);

/// Claude's arguments for one answer to `prompt`: no tools, no saved
/// session, only the user's own settings, and no MCP server.
pub fn claude_args(prompt: &str) -> Vec<OsString> {
    let mut args = claude_stdin_args();
    args.push(OsString::from(prompt));
    args
}

/// [`claude_args`] when the full rendered prompt is piped on standard input,
/// keeping session excerpts out of process arguments and OS command-line limits.
pub fn claude_stdin_args() -> Vec<OsString> {
    [
        "-p",
        "--tools",
        "",
        "--no-session-persistence",
        "--setting-sources",
        "user",
        "--strict-mcp-config",
        "--output-format",
        "text",
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

/// Blocking: Claude's answer to `prompt` about `input`, on one line and cut
/// to [`MAX_ANSWER_CHARS`]. Setting `cancelled` stops Claude and what it
/// started, as when nobody waits for the answer any more.
pub fn ask(prompt: &str, input: &str, cancelled: &AtomicBool) -> Result<String, Error> {
    run_first(
        [("claude".into(), claude_args(prompt))],
        input,
        WAIT,
        cancelled,
    )
}

/// Resolve both transcript display names and terminal agent IDs.
pub fn naming_agent(name: &str) -> Option<Agent> {
    Agent::ALL.iter().copied().find(|agent| {
        agent.display_name().eq_ignore_ascii_case(name.trim())
            || agent.name().eq_ignore_ascii_case(name.trim())
    })
}

/// Why [`ask_agent`] got no answer: the last agent run, and its failure.
#[derive(Debug)]
pub struct Unanswered {
    pub agent: Agent,
    pub error: Error,
}

/// Run only the requested provider. A failure must never forward a
/// transcript to another provider.
pub fn ask_agent(agent: Agent, prompt: &str, cancelled: &AtomicBool) -> Result<String, Unanswered> {
    let candidate = naming_candidate(agent).ok_or(Unanswered {
        agent,
        error: Error::NoAgent,
    })?;
    let answer = run_candidates([candidate], prompt, WAIT, cancelled)?;
    if agent == Agent::Copilot {
        // Even in silent mode Copilot prefixes its reply with a bullet.
        return Ok(answer.trim_start_matches('●').trim_start().to_owned());
    }
    Ok(answer)
}

/// A program [`ask_agent`] may run, and how its answer comes.
struct Candidate {
    /// The agent it runs. Codex prints its events ([`codex::read`]); the
    /// others, the answer alone.
    agent: Agent,
    program: OsString,
    args: Vec<OsString>,
}

/// Keep excerpts on stdin, out of process listings. Only use agents that
/// can run with tools disabled in a fresh directory.
fn naming_candidate(agent: Agent) -> Option<Candidate> {
    let args = match agent {
        Agent::Codex => codex_stdin_args(),
        Agent::Claude => {
            let mut args = claude_stdin_args();
            args.extend([OsString::from("--model"), OsString::from("haiku")]);
            args
        }
        Agent::Copilot => [
            "--silent",
            "--stream",
            "off",
            "--model",
            "claude-haiku-4.5",
            "--disable-builtin-mcps",
            "--available-tools=sheprd_no_tools",
            // With -p Copilot ignores stdin. The nonmatching allowlist
            // excludes even tools introduced by a newer CLI.
            "--no-custom-instructions",
            "--no-color",
        ]
        .iter()
        .map(OsString::from)
        .collect(),
        _ => return None,
    };
    Some(Candidate {
        agent,
        program: agent.name().into(),
        args,
    })
}

/// The answer of the first of `candidates` that gives one, each run for at
/// most `wait`. One not installed, failing, or answering nothing (an agent
/// signed out, say) passes to the next; one that overruns is killed and
/// reaped here, and ends the search, so a request never waits for two.
/// One stopped by `cancelled` ends it too.
pub fn run_first(
    candidates: impl IntoIterator<Item = (OsString, Vec<OsString>)>,
    input: &str,
    wait: Duration,
    cancelled: &AtomicBool,
) -> Result<String, Error> {
    let candidates = candidates.into_iter().map(|(program, args)| Candidate {
        agent: Agent::Claude,
        program,
        args,
    });
    run_candidates(candidates, input, wait, cancelled).map_err(|unanswered| unanswered.error)
}

/// [`run_first`] over `candidates`.
fn run_candidates(
    candidates: impl IntoIterator<Item = Candidate>,
    input: &str,
    wait: Duration,
    cancelled: &AtomicBool,
) -> Result<String, Unanswered> {
    let mut last = Unanswered {
        agent: Agent::Claude,
        error: Error::NoAgent,
    };
    for candidate in candidates {
        let agent = candidate.agent;
        if cancelled.load(Ordering::Acquire) {
            let error = Error::Cancelled;
            return Err(Unanswered { agent, error });
        }
        match run_one(candidate, input, wait, cancelled) {
            Ok(answer) => return Ok(answer),
            Err(error @ (Error::NoAgent | Error::Failed | Error::Empty)) => {
                last = Unanswered { agent, error };
            }
            Err(error) => return Err(Unanswered { agent, error }),
        }
    }
    Err(last)
}

/// `candidate`'s answer, or [`Error::NoAgent`] when it is not installed.
fn run_one(
    Candidate {
        agent,
        program,
        args,
    }: Candidate,
    input: &str,
    wait: Duration,
    cancelled: &AtomicBool,
) -> Result<String, Error> {
    // A fresh folder only this user can enter, removed after the run: a
    // shared one such as Linux's `/tmp` could hold another user's agent
    // settings, hooks, or MCP servers, which the agent would load.
    let folder = tempfile::Builder::new()
        .prefix("sheprd-agent-")
        .tempdir()
        .map_err(Error::Start)?;
    let mut command = crate::new_command(&program);
    // A user service's or a desktop app's `PATH` is bare; the login
    // shell's finds the agents the user's own shell runs.
    crate::login_env::apply(&mut command);
    if agent == Agent::Copilot {
        // Keep session files and user MCP configuration out of this run.
        command.env("COPILOT_HOME", folder.path());
    }
    // Its own process group, so what it starts ends with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    // Away from any checkout, so the agent reads only what it is given.
    command
        .args(args)
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(child) => answer(
            child,
            input.to_owned(),
            agent == Agent::Codex,
            wait,
            cancelled,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(Error::NoAgent),
        Err(error) => Err(Error::Start(error)),
    }
}

fn answer(
    mut child: std::process::Child,
    input: String,
    events: bool,
    wait: Duration,
    cancelled: &AtomicBool,
) -> Result<String, Error> {
    // Set when Codex acts rather than answers: the run is stopped at once.
    let acted = Arc::new(AtomicBool::new(false));
    if let Some(mut stdin) = child.stdin.take() {
        // A failed write shows as the agent's own failure or empty answer.
        thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let (sender, output) = mpsc::sync_channel(1);
    if let Some(stdout) = child.stdout.take() {
        let acted = acted.clone();
        thread::spawn(move || {
            if events {
                let _ = sender.send(codex::read(stdout, &acted));
                return;
            }
            let mut bytes = Vec::new();
            let mut limited = stdout.take(MAX_OUTPUT_BYTES);
            let _ = limited.read_to_end(&mut bytes);
            // The rest is drained so the agent never blocks on a full pipe.
            let _ = std::io::copy(&mut limited.into_inner(), &mut std::io::sink());
            let _ = sender.send(bytes);
        });
    }
    let deadline = Instant::now() + wait;
    let status = loop {
        let stop = match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if cancelled.load(Ordering::Acquire) => Error::Cancelled,
            // Another agent may answer instead.
            Ok(None) if acted.load(Ordering::Acquire) => Error::Failed,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(POLL);
                continue;
            }
            Ok(None) | Err(_) => Error::TimedOut,
        };
        end_group(&child);
        let _ = child.kill();
        let _ = child.wait();
        return Err(stop);
    };
    // What it started and left running would hold the output open.
    end_group(&child);
    let bytes = output.recv_timeout(DRAIN).unwrap_or_default();
    if !status.success() || acted.load(Ordering::Acquire) {
        return Err(Error::Failed);
    }
    let text =
        sheprd_chat_protocol::excerpt::one_line(&String::from_utf8_lossy(&bytes), MAX_ANSWER_CHARS);
    if text.is_empty() {
        return Err(Error::Empty);
    }
    Ok(text)
}

/// Kills what is left of the agent's process group. Windows has none here;
/// the bounded wait for the output keeps a leftover child from holding
/// the run there.
fn end_group(child: &std::process::Child) {
    #[cfg(unix)]
    if let Some(group) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    #[cfg(not(unix))]
    let _ = child;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
