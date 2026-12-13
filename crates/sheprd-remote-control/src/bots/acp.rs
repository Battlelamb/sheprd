//! Isolated text-only execution for built-in Sheprd ACP agents and custom ACP
//! stdio commands. Every turn runs in a fresh empty temporary directory with no
//! MCP servers, zero advertised ACP client capabilities, all permission
//! requests denied, stripped Sheprd/Herdr environment variables, a hard
//! wall-clock timeout, and process-group teardown on exit.

use super::{AgentInfo, Backend, Error, Result, Runtime, Turn, credentials::Credentials};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use sheprd_chat_protocol::Agent;
use sheprd_client::agent_manage::{find_program, search_path};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(55);
const MAX_LINE_BYTES: usize = 256 * 1024;
const MAX_REPLY_BYTES: usize = 16 * 1024;
const FETCHER: &str = "npx";

/// Returns every built-in Sheprd agent and whether a local binary (never `npx`)
/// is installed on this computer.
pub(super) fn installed_agents() -> Vec<AgentInfo> {
    let path = host_search_path();
    Agent::ALL
        .iter()
        .copied()
        .map(|agent| AgentInfo {
            id: agent.name().to_owned(),
            name: agent.display_name().to_owned(),
            installed: is_installed(agent, Some(&path)),
        })
        .collect()
}

fn host_search_path() -> OsString {
    let home = sheprd_client::local_path::home_dir();
    search_path(std::env::var_os("PATH").as_deref(), home.as_deref())
}

fn is_installed(agent: Agent, path: Option<&OsStr>) -> bool {
    if matches!(agent, Agent::Claude) && find_program("claude", path).is_some() {
        return true;
    }
    if matches!(agent, Agent::Codex) && find_program("codex", path).is_some() {
        return true;
    }
    agent
        .candidates()
        .iter()
        .filter(|(program, _)| *program != FETCHER)
        .any(|(program, _)| find_program(program, path).is_some())
}

pub(super) fn answer(
    runtime: &Runtime,
    system: &str,
    turns: &[Turn],
    question: &str,
    creds: &Credentials,
) -> Result<String> {
    let sandbox = isolated_dir()?;
    let path = host_search_path();
    if !runtime.acp_command.is_empty() {
        let program = resolve_program(&runtime.acp_command[0], Some(&path))?;
        let args: Vec<OsString> = runtime.acp_command[1..]
            .iter()
            .map(OsString::from)
            .collect();
        let prompt = format_conversation(system, turns, question);
        return run_acp_stdio(
            &program,
            &args,
            sandbox.path(),
            &path,
            &[],
            &runtime.model,
            &prompt,
            TIMEOUT,
        );
    }

    let agent: Agent = runtime.agent.parse().map_err(|_| Error::Model)?;
    let extra_env = agent_provider_env(agent, creds);
    match agent {
        Agent::Claude => {
            if let Some(claude) = find_program("claude", Some(&path)) {
                let prompt = format_turns_only(turns, question);
                return run_claude_cli(
                    &claude,
                    sandbox.path(),
                    &path,
                    &extra_env,
                    system,
                    &runtime.model,
                    &prompt,
                    TIMEOUT,
                );
            }
        }
        Agent::Codex => {
            if let Some(codex) = find_program("codex", Some(&path)) {
                let prompt = format_conversation(system, turns, question);
                return run_codex_cli(
                    &codex,
                    sandbox.path(),
                    &path,
                    &extra_env,
                    &runtime.model,
                    &prompt,
                    TIMEOUT,
                );
            }
        }
        _ => {}
    }

    let (program, args) = agent
        .candidates()
        .iter()
        .filter(|(program, _)| *program != FETCHER)
        .find_map(|(program, args)| {
            find_program(program, Some(&path)).map(|found| {
                (
                    found.into_os_string(),
                    args.iter().map(OsString::from).collect::<Vec<_>>(),
                )
            })
        })
        .ok_or(Error::Model)?;
    let prompt = format_conversation(system, turns, question);
    run_acp_stdio(
        &program,
        &args,
        sandbox.path(),
        &path,
        &extra_env,
        &runtime.model,
        &prompt,
        TIMEOUT,
    )
}

fn agent_provider_env(agent: Agent, creds: &Credentials) -> Vec<(String, String)> {
    let mapping = match agent {
        Agent::Claude => Some((Backend::Anthropic, "ANTHROPIC_API_KEY")),
        Agent::Codex => Some((Backend::Openai, "OPENAI_API_KEY")),
        Agent::Gemini | Agent::Antigravity => Some((Backend::Gemini, "GEMINI_API_KEY")),
        _ => None,
    };
    let Some((provider, env_name)) = mapping else {
        return Vec::new();
    };
    if std::env::var(env_name).is_ok_and(|v| !v.trim().is_empty()) {
        return Vec::new();
    }
    creds
        .resolve(provider)
        .map(|secret| vec![(env_name.to_owned(), secret.expose_secret().to_owned())])
        .unwrap_or_default()
}

fn resolve_program(program: &str, path: Option<&OsStr>) -> Result<OsString> {
    let candidate = Path::new(program);
    if candidate.components().count() > 1 || candidate.is_absolute() {
        return if candidate.is_file() {
            Ok(candidate.as_os_str().to_owned())
        } else {
            Err(Error::Model)
        };
    }
    find_program(program, path)
        .map(PathBuf::into_os_string)
        .ok_or(Error::Model)
}

fn isolated_dir() -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("sheprd-bot-acp-");
    let dir = builder.tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

fn format_turns_only(turns: &[Turn], question: &str) -> String {
    let recent: Vec<&Turn> = turns.iter().skip(turns.len().saturating_sub(6)).collect();
    if recent.is_empty() {
        return question.to_owned();
    }
    let mut out = String::from("Previous conversation:\n");
    for turn in recent {
        out.push_str("User: ");
        out.push_str(&turn.question);
        out.push_str("\nAssistant: ");
        out.push_str(&turn.answer);
        out.push('\n');
    }
    out.push_str("\nUser: ");
    out.push_str(question);
    out.push_str("\n\nReply with plain text only. Do not use tools or access files.");
    out
}

fn format_conversation(system: &str, turns: &[Turn], question: &str) -> String {
    let mut out = String::new();
    out.push_str(
        "System instructions (text-only bot chat; no tools, files, or commands are available):\n",
    );
    out.push_str(system.trim());
    out.push_str("\n\n");
    out.push_str(&format_turns_only(turns, question));
    out
}

fn sanitized_command(
    program: &OsStr,
    args: &[OsString],
    cwd: &Path,
    path: &OsStr,
    extra_env: &[(String, String)],
) -> Command {
    let mut cmd = sheprd_client::new_command(program);
    cmd.args(args)
        .current_dir(cwd)
        .env("PATH", path)
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, _) in std::env::vars_os() {
        if let Some(name) = k.to_str()
            && (name.starts_with("SHEPRD_")
                || name.starts_with("HERDR_")
                || matches!(name, "TMUX" | "TMUX_PANE"))
        {
            cmd.env_remove(&k);
        }
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self(Some(child))
    }

    fn as_mut(&mut self) -> Option<&mut Child> {
        self.0.as_mut()
    }

    fn kill_now(&mut self) {
        if let Some(mut child) = self.0.take() {
            kill_tree(&mut child);
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(raw) = i32::try_from(child.id())
        && let Some(pid) = rustix::process::Pid::from_raw(raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[allow(clippy::too_many_arguments)]
fn run_claude_cli(
    program: &Path,
    cwd: &Path,
    path: &OsStr,
    extra_env: &[(String, String)],
    system: &str,
    model: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let mut args: Vec<OsString> = [
        "-p",
        "--output-format",
        "text",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--permission-mode",
        "dontAsk",
        "--no-session-persistence",
        "--system-prompt",
        system,
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if !model.is_empty() {
        args.push("--model".into());
        args.push(model.into());
    }
    let mut child = ChildGuard::new(
        sanitized_command(program.as_os_str(), &args, cwd, path, extra_env)
            .spawn()
            .map_err(|_| Error::Model)?,
    );
    if let Some(mut stdin) = child.as_mut().and_then(|c| c.stdin.take()) {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let stdout = child
        .as_mut()
        .and_then(|c| c.stdout.take())
        .ok_or(Error::Model)?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut buf = Vec::new();
        let res = stdout.take(MAX_REPLY_BYTES as u64).read_to_end(&mut buf);
        let _ = tx.send(res.map(|_| buf));
    });
    let deadline = Instant::now() + timeout;
    let status = wait_until(&mut child, deadline)?;
    if !status.success() {
        return Err(Error::Model);
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    let bytes = rx
        .recv_timeout(remaining.max(Duration::from_millis(250)))
        .map_err(|_| Error::Model)?
        .map_err(|_| Error::Model)?;
    String::from_utf8(bytes)
        .map(|s| s.trim().to_owned())
        .map_err(|_| Error::Model)
}

fn run_codex_cli(
    program: &Path,
    cwd: &Path,
    path: &OsStr,
    extra_env: &[(String, String)],
    model: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let out_dir = isolated_dir()?;
    let reply_path = out_dir.path().join("reply.txt");
    let mut args: Vec<OsString> = vec![
        "exec".into(),
        "--sandbox".into(),
        "read-only".into(),
        "--skip-git-repo-check".into(),
        "--ephemeral".into(),
        "--ignore-user-config".into(),
        "--ignore-rules".into(),
        "--color".into(),
        "never".into(),
        "-C".into(),
        cwd.as_os_str().to_owned(),
        "-o".into(),
        reply_path.as_os_str().to_owned(),
    ];
    if !model.is_empty() {
        args.push("-m".into());
        args.push(model.into());
    }
    args.push("-".into());
    let mut child = ChildGuard::new(
        sanitized_command(program.as_os_str(), &args, cwd, path, extra_env)
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| Error::Model)?,
    );
    if let Some(mut stdin) = child.as_mut().and_then(|c| c.stdin.take()) {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let deadline = Instant::now() + timeout;
    let status = wait_until(&mut child, deadline)?;
    if !status.success() {
        return Err(Error::Model);
    }
    let file = fs::File::open(&reply_path).map_err(|_| Error::Model)?;
    let mut bytes = Vec::new();
    file.take(MAX_REPLY_BYTES as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Model)?;
    String::from_utf8(bytes)
        .map(|s| s.trim().to_owned())
        .map_err(|_| Error::Model)
}

fn wait_until(child: &mut ChildGuard, deadline: Instant) -> Result<std::process::ExitStatus> {
    loop {
        let Some(proc) = child.as_mut() else {
            return Err(Error::Model);
        };
        match proc.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    child.kill_now();
                    return Err(Error::Model);
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                child.kill_now();
                return Err(Error::Model);
            }
        }
    }
}

/// Runs one isolated ACP v1 JSON-RPC 2.0 turn against `program` in `cwd`.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_acp_stdio(
    program: &OsStr,
    args: &[OsString],
    cwd: &Path,
    path: &OsStr,
    extra_env: &[(String, String)],
    model: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let mut child = ChildGuard::new(
        sanitized_command(program, args, cwd, path, extra_env)
            .spawn()
            .map_err(|_| Error::Model)?,
    );
    let mut stdin = child
        .as_mut()
        .and_then(|c| c.stdin.take())
        .ok_or(Error::Model)?;
    let stdout = child
        .as_mut()
        .and_then(|c| c.stdout.take())
        .ok_or(Error::Model)?;

    let (tx, rx) = mpsc::sync_channel::<Option<Value>>(64);
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let Ok(read) = read_bounded_line(&mut reader, &mut buf, MAX_LINE_BYTES) else {
                break;
            };
            if read == 0 {
                break;
            }
            // Skip stray non-JSON log lines (same behavior as sheprd-acp).
            let Ok(value) = serde_json::from_slice::<Value>(&buf) else {
                continue;
            };
            if tx.send(Some(value)).is_err() {
                return;
            }
        }
        let _ = tx.send(None);
    });

    let deadline = Instant::now() + timeout;
    let mut send = |value: &Value| -> Result<()> {
        let line = serde_json::to_string(value).map_err(|_| Error::Model)?;
        writeln!(stdin, "{line}").map_err(|_| Error::Model)?;
        stdin.flush().map_err(|_| Error::Model)
    };

    // 1. Handshake with zero client capabilities (no fs, no terminal, no elicitation).
    send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": { "name": "sheprd-bots", "version": "1" }
        }
    }))?;
    let _init = wait_for_response(&rx, &mut send, 1, deadline, None)?;

    // 2. Open an isolated session in the empty temp dir with no MCP servers.
    let cwd_str = cwd.to_str().ok_or(Error::Model)?;
    send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/new",
        "params": {
            "cwd": cwd_str,
            "mcpServers": []
        }
    }))?;
    let opened = wait_for_response(&rx, &mut send, 2, deadline, None)?;
    let session_id = opened
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Model)?
        .to_owned();

    // 3. Apply optional model override if requested and advertised.
    if !model.is_empty() {
        let model_config_id = opened
            .get("configOptions")
            .and_then(Value::as_array)
            .and_then(|opts| {
                opts.iter().find_map(|o| {
                    let is_model = o.get("category").and_then(Value::as_str) == Some("model")
                        || o.get("id").and_then(Value::as_str) == Some("model");
                    is_model
                        .then(|| o.get("id").and_then(Value::as_str).map(str::to_owned))
                        .flatten()
                })
            });
        if let Some(config_id) = model_config_id {
            send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/set_config_option",
                "params": {
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": model
                }
            }))?;
            let _ = wait_for_response(&rx, &mut send, 3, deadline, None);
        } else if opened.get("models").is_some() {
            send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/set_model",
                "params": {
                    "sessionId": session_id,
                    "modelId": model
                }
            }))?;
            let _ = wait_for_response(&rx, &mut send, 3, deadline, None);
        }
    }

    // 4. Send the single text prompt and collect agent_message_chunk text updates.
    send(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": prompt }]
        }
    }))?;
    let mut reply = String::new();
    let _done = wait_for_response(&rx, &mut send, 4, deadline, Some(&mut reply))?;

    // Explicitly close stdin and tear down the child process group.
    drop(stdin);
    child.kill_now();
    Ok(reply.trim().to_owned())
}

fn read_bounded_line(
    reader: &mut impl BufRead,
    out: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..=pos];
            if out.len() + chunk.len() <= max {
                out.extend_from_slice(chunk);
            } else {
                out.clear();
            }
            let len = chunk.len();
            reader.consume(len);
            return Ok(total + len);
        }
        let len = available.len();
        if out.len() + len <= max {
            out.extend_from_slice(available);
        } else {
            out.clear();
        }
        reader.consume(len);
        total += len;
    }
}

fn wait_for_response(
    rx: &mpsc::Receiver<Option<Value>>,
    send: &mut impl FnMut(&Value) -> Result<()>,
    target_id: i64,
    deadline: Instant,
    mut reply: Option<&mut String>,
) -> Result<Value> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Model);
        }
        let msg = match rx.recv_timeout(remaining) {
            Ok(Some(value)) => value,
            Ok(None) | Err(RecvTimeoutError::Disconnected) | Err(RecvTimeoutError::Timeout) => {
                return Err(Error::Model);
            }
        };
        let Some(obj) = msg.as_object() else {
            continue;
        };
        // Incoming agent->client request (has both `id` and `method`): always deny/refuse.
        if let (Some(req_id), Some(method)) =
            (obj.get("id"), obj.get("method").and_then(Value::as_str))
        {
            if method == "session/request_permission" {
                let outcome = reject_permission_outcome(obj.get("params"));
                send(&json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "outcome": outcome }
                }))?;
            } else {
                send(&json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32601, "message": "Not permitted in bot chat" }
                }))?;
            }
            continue;
        }
        // Incoming notification (has `method`, no `id`): collect assistant text chunks.
        if let Some(method) = obj.get("method").and_then(Value::as_str) {
            if method == "session/update"
                && let Some(buf) = reply.as_deref_mut()
                && let Some(text) = extract_agent_text(obj.get("params"))
                && buf.len() + text.len() <= MAX_REPLY_BYTES
            {
                buf.push_str(text);
            }
            continue;
        }
        // Response to one of our requests.
        if obj.get("id").and_then(Value::as_i64) == Some(target_id) {
            if let Some(result) = obj.get("result") {
                return Ok(result.clone());
            }
            return Err(Error::Model);
        }
    }
}

fn reject_permission_outcome(params: Option<&Value>) -> Value {
    let reject_id = params
        .and_then(|p| p.get("options"))
        .and_then(Value::as_array)
        .and_then(|options| {
            options.iter().find_map(|opt| {
                let kind = opt.get("kind").and_then(Value::as_str)?;
                if matches!(kind, "reject_once" | "reject_always") {
                    opt.get("optionId").and_then(Value::as_str)
                } else {
                    None
                }
            })
        });
    match reject_id {
        Some(option_id) => json!({ "outcome": "selected", "optionId": option_id }),
        None => json!({ "outcome": "cancelled" }),
    }
}

fn extract_agent_text(params: Option<&Value>) -> Option<&str> {
    let update = params?.get("update")?;
    let kind = update.get("sessionUpdate").and_then(Value::as_str)?;
    if !matches!(kind, "agent_message_chunk" | "agent_message") {
        return None;
    }
    let content = update.get("content")?;
    if let Some(text) = content.as_str() {
        return Some(text);
    }
    if content.get("type").and_then(Value::as_str) == Some("text") {
        return content.get("text").and_then(Value::as_str);
    }
    None
}
