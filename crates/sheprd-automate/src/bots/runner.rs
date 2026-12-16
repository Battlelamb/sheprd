//! Execution runner for coordinator bot prompts (waits, triggers, owner
//! answers), tool-free nightly dreaming, and read-only look-around passes.
//!
//! Runs child commands in their own process group (on Unix) so timeouts and
//! errors tear down the full process tree.

use crate::chat;
use serde_json::json;
use sheprd_bots::{BotConfig, BotHome, preamble};
use sheprd_chat_protocol::EndpointId;
use sheprd_core_client::agent::Until;
use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

/// Wall-time limit for one headless trigger, wait, or answer turn.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);
/// Wall-time limit for one tool-free nightly dream turn.
const DREAM_TIMEOUT: Duration = Duration::from_secs(180);
/// Wall-time limit for one read-only look-around pass.
const LOOK_AROUND_TIMEOUT: Duration = Duration::from_secs(180);
/// Live chat socket send timeout before falling back to headless execution.
const LIVE_CHAT_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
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
        // 1. Prefer delivering directly to the bot's live Home Chat when open.
        if let Some(raw_ep) = config.home_endpoint_id.as_deref()
            && let Ok(endpoint) = raw_ep.parse::<EndpointId>()
        {
            let stop = AtomicBool::new(false);
            let until = Until {
                deadline: Instant::now() + LIVE_CHAT_TIMEOUT,
                stop: &stop,
            };
            if chat::send_prompt(&endpoint, prompt, false, false, until).is_ok() {
                return Ok("delivered to live Home Chat".to_owned());
            }
        }

        // 2. Otherwise run a headless agent turn in the bot home with `bot-mcp`.
        let soul = home.read_soul().unwrap_or_default();
        let memory = home.read_memory().unwrap_or_default();
        let full_prompt = format!(
            "{}\n\n{prompt}",
            preamble::build_preamble(config, &soul, &memory, false)
        );
        let mcp_json = bot_mcp_config_json(home)?;
        let cmd = build_agent_command(config, &mcp_json, AgentRunMode::Coordinator)?;
        run_command_capture(cmd, home.path(), &full_prompt, PROMPT_TIMEOUT)
    }

    fn run_dream(
        &self,
        home: &BotHome,
        config: &BotConfig,
        prompt: &str,
    ) -> Result<String, String> {
        let cmd = build_agent_command(config, "", AgentRunMode::ToolFreeDream)?;
        run_command_capture(cmd, home.path(), prompt, DREAM_TIMEOUT)
    }

    fn run_look_around(
        &self,
        home: &BotHome,
        config: &BotConfig,
        prompt: &str,
    ) -> Result<String, String> {
        let mcp_json = bot_mcp_config_json(home)?;
        let cmd = build_agent_command(config, &mcp_json, AgentRunMode::ReadOnlyLookAround)?;
        run_command_capture(cmd, home.path(), prompt, LOOK_AROUND_TIMEOUT)
    }
}

#[derive(Clone, Copy)]
enum AgentRunMode {
    Coordinator,
    ToolFreeDream,
    ReadOnlyLookAround,
}

fn bot_mcp_config_json(home: &BotHome) -> Result<String, String> {
    let acp = chat::find_program()
        .ok_or_else(|| "sheprd-acp not found on PATH for bot-mcp".to_owned())?;
    let acp_str = acp
        .to_str()
        .ok_or_else(|| "sheprd-acp path is not valid UTF-8".to_owned())?;
    let mut args = vec![
        "bot-mcp".to_owned(),
        "--bot".to_owned(),
        home.slug().as_str().to_owned(),
    ];
    if let Some(root) = home.path().parent().and_then(Path::to_str) {
        args.push("--root".to_owned());
        args.push(root.to_owned());
    }
    let cfg = json!({
        "mcpServers": {
            "sheprd-bot": {
                "command": acp_str,
                "args": args,
            }
        }
    });
    serde_json::to_string(&cfg).map_err(|e| format!("encode bot-mcp config: {e}"))
}

fn build_agent_command(
    config: &BotConfig,
    mcp_json: &str,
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
                    cmd.args([
                        "--strict-mcp-config",
                        "--mcp-config",
                        mcp_json,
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
                    cmd.args([
                        "--restricted",
                        "--strict-mcp-config",
                        "--mcp-config",
                        mcp_json,
                        "--allowedTools",
                        "Read,Grep,Glob,mcp__sheprd-bot__bot_suggest,mcp__sheprd-bot__bot_item_list,mcp__sheprd-bot__bot_item_show,mcp__sheprd-bot__bot_home_read",
                        "--permission-mode",
                        "dontAsk",
                    ]);
                }
            }
            Ok(cmd)
        }
        "codex" => {
            let mut cmd = sheprd_client::new_command("codex");
            cmd.args(["exec", "--ephemeral"]);
            if !model.is_empty() {
                cmd.args(["--model", model]);
            }
            match mode {
                AgentRunMode::Coordinator => {
                    cmd.args(["-c", "approval_policy=\"never\""]);
                }
                AgentRunMode::ToolFreeDream => {
                    cmd.args([
                        "--sandbox",
                        "read-only",
                        "--disable",
                        "shell_tool",
                        "--disable",
                        "unified_exec",
                        "--disable",
                        "apps",
                        "--disable",
                        "browser_use",
                        "--disable",
                        "computer_use",
                        "-c",
                        "approval_policy=\"never\"",
                    ]);
                }
                AgentRunMode::ReadOnlyLookAround => {
                    cmd.args(["--sandbox", "read-only", "-c", "approval_policy=\"never\""]);
                }
            }
            Ok(cmd)
        }
        other => Err(format!(
            "headless execution is not supported for agent `{other}` (use claude or codex)"
        )),
    }
}

/// Spawn `command` in its own process group, feed `stdin_text`, wait up to
/// `timeout`, kill the entire process group on timeout/error, and return stdout.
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
    if let Some(mut stdin) = child.stdin.take() {
        let payload = stdin_text.to_owned();
        thread::spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
        });
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_reader = thread::spawn(move || read_bounded(stdout_pipe));
    let err_reader = thread::spawn(move || read_bounded(stderr_pipe));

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

    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let status = status?;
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
    }
    let _ = child.kill();
    let _ = child.wait();
}
