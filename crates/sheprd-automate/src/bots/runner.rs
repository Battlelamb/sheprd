//! Execution runner for coordinator bot prompts (waits, triggers, owner
//! answers), tool-free nightly dreaming, and read-only look-around passes.
//!
//! Runs child commands in their own process group (on Unix) so timeouts,
//! errors, and lingering descendants holding output pipes open are always
//! terminated cleanly without stalling the scheduler.

use crate::chat;
use serde_json::{Value, json};
use sheprd_bots::{BotConfig, BotHome, preamble};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// Wall-time limit for one headless trigger, wait, or answer turn.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);
/// Wall-time limit for one tool-free nightly dream turn.
const DREAM_TIMEOUT: Duration = Duration::from_secs(180);
/// Wall-time limit for one read-only look-around pass.
const LOOK_AROUND_TIMEOUT: Duration = Duration::from_secs(180);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Maximum time to wait for stdout/stderr readers to reach EOF after the main
/// child process exits before forcibly killing lingering descendants.
const OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(2);
/// Final short wait for pipes to close after forcibly killing lingering descendants.
const POST_KILL_DRAIN: Duration = Duration::from_millis(500);
#[cfg(unix)]
const KILL_GRACE: Duration = Duration::from_secs(2);
const MAX_OUTPUT_BYTES: usize = 512 * 1024;

/// Execution seam for bot background jobs (real CLI/chat runner in production,
/// deterministic fake in unit tests).
pub trait BotExecutor {
    /// Submit a prompt for a trigger, wait, or queued owner answer.
    fn run_prompt(
        &self,
        home: &BotHome,
        config: &BotConfig,
        prompt: &str,
    ) -> Result<String, String>;

    /// Run a strictly tool-free nightly dreaming turn and return the model reply.
    fn run_dream(&self, home: &BotHome, config: &BotConfig, prompt: &str)
    -> Result<String, String>;

    /// Run a read-only proactive look-around turn.
    fn run_look_around(
        &self,
        home: &BotHome,
        config: &BotConfig,
        prompt: &str,
    ) -> Result<String, String>;
}

/// Sentinel reply returned when a prompt was delivered directly to an open
/// live Home Chat (where the interactive transcript already holds the reply).
pub(crate) const LIVE_HOME_CHAT_DELIVERED: &str = "delivered to live Home Chat";
/// Maximum characters of a headless trigger/wait report archived in the bot journal.
const MAX_REPORT_JOURNAL_CHARS: usize = 4_000;
/// Maximum characters of a headless trigger/wait report surfaced in `background_runs.summary`.
const MAX_REPORT_SUMMARY_CHARS: usize = 400;

/// Persist a non-quiet headless trigger/wait report into the bot's monthly
/// journal (`memory/journal/<YYYY-MM>.md`) and return a compact excerpt for
/// `background_runs.summary` (plus the bounded full report for item comments).
///
/// Returns `None` when the reply is empty, `__SHEPRD_QUIET__`, or was already
/// delivered to a live Home Chat.
pub(crate) fn persist_headless_report(
    home: &BotHome,
    kind: &str,
    name: &str,
    reply: &str,
    now: i64,
) -> Option<(String, String)> {
    let trimmed = reply.trim();
    if trimmed.is_empty()
        || trimmed == sheprd_bots::QUIET_MARKER
        || trimmed == LIVE_HOME_CHAT_DELIVERED
    {
        return None;
    }
    let bounded_full = truncate_report_chars(trimmed, MAX_REPORT_JOURNAL_CHARS);
    let compact_summary = truncate_report_chars(
        &trimmed.split_whitespace().collect::<Vec<_>>().join(" "),
        MAX_REPORT_SUMMARY_CHARS,
    );
    let ts = jiff::Timestamp::from_second(now).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let year_month = ts.strftime("%Y-%m").to_string();
    let stamp = ts.strftime("%Y-%m-%d %H:%M UTC").to_string();
    let entry = format!("- [{stamp}] [{kind}: {name}] {bounded_full}");
    let _ = home.append_journal(&year_month, &entry);
    Some((compact_summary, bounded_full))
}

fn truncate_report_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{out}…")
    } else {
        out
    }
}

/// Default production executor: delivers to the bot's live `sheprd-acp` Home
/// Chat when reachable, or runs a bounded headless agent turn in the bot's home
/// folder with `bot-mcp` (full tools for triggers/waits, tool-free for dreaming,
/// read-only for look-around).
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveBotExecutor;

impl BotExecutor for LiveBotExecutor {
    fn run_prompt(
        &self,
        home: &BotHome,
        config: &BotConfig,
        prompt: &str,
    ) -> Result<String, String> {
        // 1. Prefer delivering directly to the bot's live Home Chat when open
        //    (works across Unix domain sockets and Windows named pipes).
        if sheprd_remote_control::bots::try_send_live_bot_prompt(
            config.home_endpoint_id.as_deref(),
            prompt,
        ) {
            return Ok(LIVE_HOME_CHAT_DELIVERED.to_owned());
        }

        // 2. Otherwise run a headless agent turn in the bot home with `bot-mcp`.
        let soul = home.read_soul().unwrap_or_default();
        let memory = home.read_memory().unwrap_or_default();
        let full_prompt = format!(
            "{}\n\n{prompt}",
            preamble::build_preamble(config, &soul, &memory, false)
        );
        let mcp = resolve_bot_mcp_spec(home)?;
        let cmd = build_agent_command(config, Some(&mcp), AgentRunMode::Coordinator)?;
        run_command_capture(cmd, home.path(), &full_prompt, PROMPT_TIMEOUT)
    }

    fn run_dream(
        &self,
        home: &BotHome,
        config: &BotConfig,
        prompt: &str,
    ) -> Result<String, String> {
        let cmd = build_agent_command(config, None, AgentRunMode::ToolFreeDream)?;
        run_command_capture(cmd, home.path(), prompt, DREAM_TIMEOUT)
    }

    fn run_look_around(
        &self,
        home: &BotHome,
        config: &BotConfig,
        prompt: &str,
    ) -> Result<String, String> {
        let mcp = resolve_bot_mcp_spec(home)?;
        let cmd = build_agent_command(config, Some(&mcp), AgentRunMode::ReadOnlyLookAround)?;
        run_command_capture(cmd, home.path(), prompt, LOOK_AROUND_TIMEOUT)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentRunMode {
    Coordinator,
    ToolFreeDream,
    ReadOnlyLookAround,
}

#[derive(Clone, Debug)]
pub(crate) struct BotMcpSpec {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
}

impl BotMcpSpec {
    fn claude_mcp_json(&self) -> Result<String, String> {
        let cfg = json!({
            "mcpServers": {
                "sheprd-bot": {
                    "command": self.program,
                    "args": self.args,
                }
            }
        });
        serde_json::to_string(&cfg).map_err(|e| format!("encode bot-mcp config: {e}"))
    }

    fn codex_overrides(&self) -> Vec<String> {
        let program = Value::from(self.program.clone());
        let args = Value::from(self.args.clone());
        vec![
            "-c".to_owned(),
            format!("mcp_servers.sheprd-bot.command={program}"),
            "-c".to_owned(),
            format!("mcp_servers.sheprd-bot.args={args}"),
        ]
    }
}

fn resolve_bot_mcp_spec(home: &BotHome) -> Result<BotMcpSpec, String> {
    let acp = chat::find_program()
        .ok_or_else(|| "sheprd-acp not found on PATH for bot-mcp".to_owned())?;
    let program = acp
        .to_str()
        .ok_or_else(|| "sheprd-acp path is not valid UTF-8".to_owned())?
        .to_owned();
    let mut args = vec![
        "bot-mcp".to_owned(),
        "--bot".to_owned(),
        home.slug().as_str().to_owned(),
    ];
    if let Some(root) = home.path().parent().and_then(Path::to_str) {
        args.push("--root".to_owned());
        args.push(root.to_owned());
    }
    Ok(BotMcpSpec { program, args })
}

pub(crate) fn build_agent_command(
    config: &BotConfig,
    mcp: Option<&BotMcpSpec>,
    mode: AgentRunMode,
) -> Result<Command, String> {
    let agent = config.agent.trim().to_ascii_lowercase();
    let model = config.model.trim();
    match agent.as_str() {
        "" | "claude" => {
            let mut cmd = sheprd_client::new_command("claude");
            cmd.arg("--print").arg("--no-session-persistence");
            if !model.is_empty() {
                cmd.args(["--model", model]);
            }
            match mode {
                AgentRunMode::Coordinator => {
                    let mcp_json = mcp
                        .ok_or_else(|| "bot-mcp spec required for coordinator turn".to_owned())?
                        .claude_mcp_json()?;
                    cmd.args([
                        "--strict-mcp-config",
                        "--mcp-config",
                        &mcp_json,
                        "--permission-mode",
                        "acceptEdits",
                    ]);
                }
                AgentRunMode::ToolFreeDream => {
                    cmd.args([
                        "--restricted",
                        "--tools",
                        "",
                        "--strict-mcp-config",
                        "--disable-slash-commands",
                        "--permission-mode",
                        "dontAsk",
                    ]);
                }
                AgentRunMode::ReadOnlyLookAround => {
                    let mcp_json = mcp
                        .ok_or_else(|| "bot-mcp spec required for look-around".to_owned())?
                        .claude_mcp_json()?;
                    cmd.args([
                        "--restricted",
                        "--strict-mcp-config",
                        "--disable-slash-commands",
                        "--tools",
                        "Read,Grep,Glob",
                        "--mcp-config",
                        &mcp_json,
                        "--allowedTools",
                        "Read,Grep,Glob,mcp__sheprd-bot__bot_suggest,mcp__sheprd-bot__bot_item_list,mcp__sheprd-bot__bot_item_show,mcp__sheprd-bot__bot_home_read",
                        "--permission-mode",
                        "dontAsk",
                    ]);
                    for repo in &config.observed_repos {
                        let trimmed = repo.trim();
                        if !trimmed.is_empty() && Path::new(trimmed).is_dir() {
                            cmd.args(["--add-dir", trimmed]);
                        }
                    }
                }
            }
            Ok(cmd)
        }
        "codex" => match mode {
            AgentRunMode::Coordinator => {
                let spec =
                    mcp.ok_or_else(|| "bot-mcp spec required for coordinator turn".to_owned())?;
                let mut cmd = sheprd_client::new_command("codex");
                cmd.args(["exec", "--ephemeral"]);
                if !model.is_empty() {
                    cmd.args(["--model", model]);
                }
                cmd.args(["-c", "approval_policy=\"never\""]);
                cmd.args(spec.codex_overrides());
                Ok(cmd)
            }
            // Mirrors `crate::agents::read_only::chat_args`: Codex inherits user/project
            // MCP servers and tool configs that cannot be stripped reliably, so unattended
            // tool-free dreaming and read-only look-around require Claude.
            AgentRunMode::ToolFreeDream | AgentRunMode::ReadOnlyLookAround => Err(
                "unattended tool-free dreaming and read-only look-around require `claude` \
                 (Codex inherits configured MCP servers and cannot be strictly confined)"
                    .to_owned(),
            ),
        },
        other => Err(format!(
            "headless execution is not supported for agent `{other}` (use claude or codex)"
        )),
    }
}

/// Spawn `command` in its own process group, feed `stdin_text`, enforce `timeout`
/// across BOTH process execution AND stdout/stderr collection, kill the entire
/// process group on timeout/error or lingering pipe holders, and return stdout.
pub(crate) fn run_command_capture(
    mut command: Command,
    cwd: &Path,
    stdin_text: &str,
    timeout: Duration,
) -> Result<String, String> {
    command
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_process_group(&mut command);

    let mut child = command.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    let child_pid = child.id();

    if let Some(mut stdin) = child.stdin.take() {
        let payload = stdin_text.to_owned();
        thread::spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
        });
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = out_tx.send(read_bounded(stdout_pipe));
    });
    thread::spawn(move || {
        let _ = err_tx.send(read_bounded(stderr_pipe));
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_child_tree(&mut child);
                    break Err("timed out".to_owned());
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(error) => {
                kill_child_tree(&mut child);
                break Err(format!("wait failed: {error}"));
            }
        }
    };

    // Keep the deadline active while collecting stdout/stderr so an orphaned
    // grandchild holding a pipe open can never stall the scheduler.
    let drain_deadline = deadline.min(Instant::now() + OUTPUT_DRAIN_GRACE);
    let mut stdout = recv_until(&out_rx, drain_deadline);
    let mut stderr = recv_until(&err_rx, drain_deadline);
    if stdout.is_none() || stderr.is_none() {
        kill_process_group_pid(child_pid);
        let kill_deadline = Instant::now() + POST_KILL_DRAIN;
        if stdout.is_none() {
            stdout = recv_until(&out_rx, kill_deadline);
        }
        if stderr.is_none() {
            stderr = recv_until(&err_rx, kill_deadline);
        }
    }

    let status = status?;
    let stdout = stdout.unwrap_or_default();
    let stderr = stderr.unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        let code = status.code().unwrap_or(-1);
        let detail = stderr.trim();
        if detail.is_empty() {
            Err(format!("agent exited with status {code}"))
        } else {
            Err(format!("agent exited with status {code}: {detail}"))
        }
    }
}

fn recv_until(rx: &mpsc::Receiver<String>, deadline: Instant) -> Option<String> {
    let wait = deadline.saturating_duration_since(Instant::now());
    rx.recv_timeout(wait).ok()
}

fn read_bounded(pipe: Option<impl Read>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut buf = Vec::new();
    let mut handle = pipe.by_ref().take(MAX_OUTPUT_BYTES as u64);
    let _ = handle.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

pub(crate) fn configure_process_group(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(not(unix))]
    let _ = command;
}

/// Terminate `child` and every descendant process in its process group / tree.
pub(crate) fn kill_child_tree(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pgid) = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap_or(0)) {
        use rustix::process::{Signal, kill_process_group, test_kill_process_group};
        let _ = kill_process_group(pgid, Signal::TERM);
        let grace_end = Instant::now() + KILL_GRACE;
        let mut reaped = false;
        while Instant::now() < grace_end {
            if !reaped && matches!(child.try_wait(), Ok(Some(_))) {
                reaped = true;
            }
            if reaped && test_kill_process_group(pgid).is_err() {
                return;
            }
            thread::sleep(POLL_INTERVAL);
        }
        let _ = kill_process_group(pgid, Signal::KILL);
        if !reaped {
            let _ = child.kill();
            let _ = child.wait();
        }
        return;
    }
    #[cfg(windows)]
    {
        let pid = child.id().to_string();
        let _ = sheprd_client::new_command("taskkill")
            .args(["/T", "/F", "/PID", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = child.wait();
        return;
    }
    #[allow(unreachable_code)]
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Forcibly kill any remaining descendants in the process group of `pid` even
/// after the group leader has already exited and been reaped.
fn kill_process_group_pid(pid: u32) {
    #[cfg(unix)]
    if let Some(pgid) = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap_or(0)) {
        use rustix::process::{Signal, kill_process_group};
        let _ = kill_process_group(pgid, Signal::TERM);
        thread::sleep(POLL_INTERVAL);
        let _ = kill_process_group(pgid, Signal::KILL);
    }
    #[cfg(windows)]
    {
        let pid_str = pid.to_string();
        let _ = sheprd_client::new_command("taskkill")
            .args(["/T", "/F", "/PID", &pid_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}
