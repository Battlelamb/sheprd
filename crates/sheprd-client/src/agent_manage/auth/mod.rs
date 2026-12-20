//! Headless authentication helpers and passive sign-in detection for ACP
//! coding agents so phones and desktops can sign into any agent on a host
//! without a local browser on that host.

mod credentials;

pub use credentials::{
    ApiKeyCapture, api_key_env_var, extract_device_code, extract_url_for_agent,
    is_allowed_auth_url, is_authenticated, is_authenticated_in, load_env_file,
    register_api_key_capture, save_api_key, saved_env, strip_ansi,
};
#[cfg(test)]
pub(crate) use credentials::{save_api_key_to, saved_env_in};

use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossbeam_channel::{Receiver, Sender, unbounded};
use sheprd_chat_protocol::{Agent, AuthMethodKind, AuthOption, AuthPrompt, AuthState};

use super::{Error, Result, find_program};

const OUTPUT_LINE_LIMIT: usize = 400;

/// Events emitted by an active headless login subprocess.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuthEvent {
    Progress {
        url: Option<String>,
        user_code: Option<String>,
        instructions: String,
        expects_code: bool,
    },
    Succeeded,
    Failed(String),
}

/// Manages one active agent sign-in flow (either API key entry or a headless
/// CLI login subprocess streaming OAuth URLs / device codes).
pub struct AuthRunner {
    pub agent: Agent,
    pub method_id: String,
    events: Receiver<AuthEvent>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    child: Arc<Mutex<Option<Child>>>,
    stopped: Arc<AtomicBool>,
}

impl Drop for AuthRunner {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AuthRunner {
    /// Creates an in-memory runner waiting for the user to submit an API key.
    pub fn api_key(agent: Agent) -> Self {
        let (_tx, rx) = unbounded();
        Self {
            agent,
            method_id: "api_key".to_owned(),
            events: rx,
            stdin: Arc::new(Mutex::new(None)),
            child: Arc::new(Mutex::new(None)),
            stopped: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Spawns the agent's headless sign-in CLI and streams extracted OAuth URLs
    /// and device codes back through [`Self::drain`].
    pub fn spawn_cli(
        agent: Agent,
        method_id: &str,
        cwd: &Path,
        search_path: Option<&OsStr>,
    ) -> Result<Self> {
        let spec = login_command(agent, method_id)
            .ok_or_else(|| Error::NoLoginCommand(agent.display_name()))?;
        let program_path = find_program(spec.program, search_path)
            .map(|p| p.into_os_string())
            .unwrap_or_else(|| spec.program.into());
        let mut cmd = build_login_command(&program_path, spec.args);
        cmd.current_dir(cwd);
        if let Some(path) = search_path {
            cmd.env("PATH", path);
        }
        Self::spawn_command(agent, method_id, cmd, spec.expects_code, spec.program)
    }

    /// Spawns a pre-built login command (for example, one wrapped over SSH via
    /// [`remote_login_script`]) and streams extracted OAuth URLs and device
    /// codes through [`Self::drain`].
    pub fn spawn_command(
        agent: Agent,
        method_id: &str,
        mut cmd: std::process::Command,
        expects_code: bool,
        program_label: &str,
    ) -> Result<Self> {
        let (tx, rx) = unbounded();
        let (child, stdin) = spawn_login_child(&mut cmd, program_label)?;
        let stdin_slot = Arc::new(Mutex::new(stdin));
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let stopped = Arc::new(AtomicBool::new(false));

        let waiter_child = Arc::clone(&child_slot);
        let waiter_stdin = Arc::clone(&stdin_slot);
        let waiter_stopped = Arc::clone(&stopped);
        let _ = thread::Builder::new()
            .name("acp-auth-wait".to_owned())
            .spawn(move || {
                drive_login_child(
                    agent,
                    expects_code,
                    tx,
                    waiter_child,
                    waiter_stdin,
                    waiter_stopped,
                );
            });

        Ok(Self {
            agent,
            method_id: method_id.to_owned(),
            events: rx,
            stdin: stdin_slot,
            child: child_slot,
            stopped,
        })
    }

    /// Runs a login command inside a scoped gateway closure (for example,
    /// `remote_route::with_command` for cloud providers that keep temporary SSH
    /// config and host-key files alive until the closure returns). The closure
    /// stays alive on a background thread until the child exits or [`Self::stop`]
    /// is called, so temporary files are never removed while SSH is still using
    /// them.
    pub fn spawn_scoped(
        agent: Agent,
        method_id: &str,
        expects_code: bool,
        program_label: String,
        run_in_scope: impl FnOnce(
            &AtomicBool,
            Box<dyn FnOnce(std::process::Command) -> Result<()> + Send>,
        ) -> Result<()>
        + Send
        + 'static,
    ) -> Self {
        let (tx, rx) = unbounded();
        let stdin_slot = Arc::new(Mutex::new(None));
        let child_slot = Arc::new(Mutex::new(None));
        let stopped = Arc::new(AtomicBool::new(false));

        let scope_tx = tx.clone();
        let scope_stdin = Arc::clone(&stdin_slot);
        let scope_child = Arc::clone(&child_slot);
        let scope_stopped = Arc::clone(&stopped);
        let outer_stopped = Arc::clone(&stopped);
        let _ = thread::Builder::new()
            .name("acp-auth-scope".to_owned())
            .spawn(move || {
                let inner_tx = scope_tx.clone();
                let res = run_in_scope(
                    &outer_stopped,
                    Box::new(move |mut cmd| {
                        if scope_stopped.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        let (child, stdin) = spawn_login_child(&mut cmd, &program_label)?;
                        *scope_stdin.lock().unwrap_or_else(PoisonError::into_inner) = stdin;
                        *scope_child.lock().unwrap_or_else(PoisonError::into_inner) = Some(child);
                        drive_login_child(
                            agent,
                            expects_code,
                            inner_tx,
                            scope_child,
                            scope_stdin,
                            scope_stopped,
                        );
                        Ok(())
                    }),
                );
                if let Err(error) = res
                    && !outer_stopped.load(Ordering::Acquire)
                {
                    let _ = scope_tx.send(AuthEvent::Failed(error.to_string()));
                }
            });

        Self {
            agent,
            method_id: method_id.to_owned(),
            events: rx,
            stdin: stdin_slot,
            child: child_slot,
            stopped,
        }
    }

    pub fn drain(&self) -> Vec<AuthEvent> {
        let mut out = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            out.push(event);
        }
        out
    }

    pub fn send_input(&self, line: &str) -> Result<()> {
        let mut guard = self.stdin.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(stdin) = guard.as_mut() else {
            return Err(Error::NoStdin);
        };
        writeln!(stdin, "{line}").map_err(Error::SendInput)?;
        let _ = stdin.flush();
        Ok(())
    }

    pub fn stop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        *self.stdin.lock().unwrap_or_else(PoisonError::into_inner) = None;
        if let Some(mut child) = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            kill_child(&mut child);
        }
    }
}

fn kill_child(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(raw) = i32::try_from(child.id())
        && let Some(pid) = rustix::process::Pid::from_raw(raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_login_child(
    cmd: &mut std::process::Command,
    program_label: &str,
) -> Result<(Child, Option<ChildStdin>)> {
    cmd.env("NO_BROWSER", "true")
        .env("BROWSER", "echo")
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|source| Error::Spawn {
        program: program_label.to_owned(),
        source,
    })?;
    let stdin = child.stdin.take();
    Ok((child, stdin))
}

fn drive_login_child(
    agent: Agent,
    expects_code: bool,
    tx: Sender<AuthEvent>,
    child_slot: Arc<Mutex<Option<Child>>>,
    stdin_slot: Arc<Mutex<Option<ChildStdin>>>,
    stopped: Arc<AtomicBool>,
) {
    let (stdout, stderr) = {
        let mut guard = child_slot.lock().unwrap_or_else(PoisonError::into_inner);
        match guard.as_mut() {
            Some(child) => (child.stdout.take(), child.stderr.take()),
            None => return,
        }
    };
    let shared_state = Arc::new(Mutex::new(ExtractedAuth::new(expects_code)));
    let out_handle = stdout.and_then(|out| {
        spawn_reader(
            "acp-auth-out",
            agent,
            out,
            tx.clone(),
            Arc::clone(&shared_state),
        )
    });
    let err_handle = stderr.and_then(|err| {
        spawn_reader(
            "acp-auth-err",
            agent,
            err,
            tx.clone(),
            Arc::clone(&shared_state),
        )
    });

    let status = loop {
        if stopped.load(Ordering::Acquire) {
            *stdin_slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
            if let Some(mut child) = child_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                kill_child(&mut child);
            }
            return;
        }
        let poll = {
            let mut guard = child_slot.lock().unwrap_or_else(PoisonError::into_inner);
            match guard.as_mut() {
                Some(child) => child.try_wait(),
                None => return,
            }
        };
        match poll {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(error) => break Err(error),
        }
    };

    *stdin_slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
    let _ = child_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(h) = out_handle {
        let _ = h.join();
    }
    if let Some(h) = err_handle {
        let _ = h.join();
    }

    if stopped.load(Ordering::Acquire) {
        return;
    }

    match status {
        Ok(exit) if exit.success() => {
            let _ = tx.send(AuthEvent::Succeeded);
        }
        Ok(exit) => {
            let detail = shared_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .last_line
                .clone();
            let msg = if detail.is_empty() {
                format!("Sign-in exited with status {}", exit.code().unwrap_or(-1))
            } else {
                detail
            };
            let _ = tx.send(AuthEvent::Failed(msg));
        }
        Err(error) => {
            let _ = tx.send(AuthEvent::Failed(error.to_string()));
        }
    }
}

struct LoginSpec {
    program: &'static str,
    args: &'static [&'static str],
    expects_code: bool,
}

fn login_command(agent: Agent, method_id: &str) -> Option<LoginSpec> {
    match (agent, method_id) {
        (Agent::Claude, "oauth") => Some(LoginSpec {
            program: "claude",
            args: &["auth", "login"],
            expects_code: true,
        }),
        (Agent::Codex, "device_auth") => Some(LoginSpec {
            program: "codex",
            args: &["login", "--device-auth"],
            expects_code: false,
        }),
        (Agent::Copilot, "device_auth") => Some(LoginSpec {
            program: "copilot",
            args: &["login"],
            expects_code: false,
        }),
        (Agent::Gemini, "oauth") => Some(LoginSpec {
            program: "gemini",
            args: &[],
            expects_code: true,
        }),
        (Agent::Kimi, "device_auth") => Some(LoginSpec {
            program: "kimi",
            args: &["login"],
            expects_code: false,
        }),
        (Agent::Muse, "oauth") => Some(LoginSpec {
            program: "muse",
            args: &["login"],
            expects_code: true,
        }),
        (Agent::Antigravity, "oauth") => Some(LoginSpec {
            program: "agy",
            args: &["acp", "--login"],
            expects_code: false,
        }),
        (Agent::Opencode, "oauth") => Some(LoginSpec {
            program: "opencode",
            args: &["auth", "login"],
            expects_code: true,
        }),
        _ => None,
    }
}

/// POSIX shell script that runs `agent`'s headless login command on a remote
/// Unix host, wrapping with `/usr/bin/script` on Linux when present so CLIs
/// still emit OAuth/device URLs without a local TTY.
pub fn remote_login_script(agent: Agent, method_id: &str) -> Option<(String, bool)> {
    let spec = login_command(agent, method_id)?;
    let mut quoted = crate::shell_quote(spec.program);
    for arg in spec.args {
        quoted.push(' ');
        quoted.push_str(&crate::shell_quote(arg));
    }
    let inner = crate::shell_quote(&quoted);
    let script = format!(
        "export PATH=\"$HOME/.local/bin:$HOME/.opencode/bin:$HOME/.npm-global/bin:$HOME/.volta/bin:$HOME/.bun/bin:$HOME/.local/share/mise/shims:$HOME/.asdf/shims:/opt/homebrew/bin:/usr/local/bin:$PATH\"\n\
         export NO_BROWSER=true BROWSER=echo NO_COLOR=1 CLICOLOR=0 TERM=dumb\n\
         if [ \"$(uname -s)\" = Linux ] && [ -x /usr/bin/script ]; then\n\
           exec /usr/bin/script -qefc {inner} /dev/null\n\
         else\n\
           exec {quoted}\n\
         fi\n"
    );
    Some((script, spec.expects_code))
}

/// POSIX shell script that reads an API key value from stdin and stores
/// `KEY=VALUE` privately (`0600`) in Sheprd's config directory on a
/// remote Unix host, keeping the secret out of command arguments.
pub fn remote_save_api_key_script(agent: Agent, key_name: &str) -> String {
    let file = format!("{}.env", agent.name());
    format!(
        "set -eu\n\
         umask 077\n\
         IFS= read -r KEY_VAL\n\
         [ -n \"$KEY_VAL\" ] || {{ echo 'Empty API key' >&2; exit 1; }}\n\
         DIR=\"${{XDG_CONFIG_HOME:-$HOME/.config}}/sheprd/agent-env\"\n\
         FILE=\"$DIR/{file}\"\n\
         mkdir -p \"$DIR\"\n\
         chmod 700 \"$DIR\"\n\
         TMP=\"$(mktemp \"$DIR/.tmp.XXXXXX\")\"\n\
         trap 'rm -f \"$TMP\"' EXIT\n\
         SRC=\"$FILE\"\n\
         if [ ! -e \"$SRC\" ]; then SRC=\"$HOME/.herdr/agent-env/{file}\"; fi\n\
         if [ -f \"$SRC\" ]; then\n\
           grep -v '^{key_name}=' \"$SRC\" > \"$TMP\" || [ \"$?\" -eq 1 ]\n\
         fi\n\
         printf '%s=%s\\n' '{key_name}' \"$KEY_VAL\" >> \"$TMP\"\n\
         chmod 600 \"$TMP\"\n\
         mv \"$TMP\" \"$FILE\"\n\
         trap - EXIT\n"
    )
}

/// Builds a command wrapped in `script` on Linux when available so CLIs that
/// check `isatty` still print their interactive OAuth/device URLs.
fn build_login_command(program: &OsStr, args: &[&str]) -> std::process::Command {
    #[cfg(target_os = "linux")]
    if Path::new("/usr/bin/script").exists() {
        let mut quoted = crate::shell_quote(&program.to_string_lossy());
        for arg in args {
            quoted.push(' ');
            quoted.push_str(&crate::shell_quote(arg));
        }
        let mut cmd = crate::new_command("/usr/bin/script");
        cmd.args(["-qefc", &quoted, "/dev/null"]);
        return cmd;
    }
    let mut cmd = crate::new_command(program);
    cmd.args(args);
    cmd
}

struct ExtractedAuth {
    url: Option<String>,
    user_code: Option<String>,
    expects_code: bool,
    last_line: String,
}

impl ExtractedAuth {
    fn new(expects_code: bool) -> Self {
        Self {
            url: None,
            user_code: None,
            expects_code,
            last_line: String::new(),
        }
    }
}

fn spawn_reader<R: std::io::Read + Send + 'static>(
    name: &str,
    agent: Agent,
    stream: R,
    tx: Sender<AuthEvent>,
    shared: Arc<Mutex<ExtractedAuth>>,
) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let Ok(read) = reader.read_until(b'\n', &mut buf) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                let raw = String::from_utf8_lossy(&buf);
                for segment in raw.split('\r') {
                    let clean = strip_ansi(segment).trim().to_owned();
                    if clean.is_empty() {
                        continue;
                    }
                    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.last_line = clean.chars().take(OUTPUT_LINE_LIMIT).collect();
                    let mut changed = false;
                    if let Some(url) = extract_url_for_agent(agent, &clean)
                        && guard.url.as_deref() != Some(url.as_str())
                    {
                        guard.url = Some(url);
                        changed = true;
                    }
                    if let Some(code) = extract_device_code(&clean)
                        && guard.user_code.as_deref() != Some(code.as_str())
                    {
                        guard.user_code = Some(code);
                        changed = true;
                    }
                    if clean.to_ascii_lowercase().contains("paste")
                        && clean.to_ascii_lowercase().contains("code")
                    {
                        guard.expects_code = true;
                        changed = true;
                    }
                    if changed {
                        let instructions = match (&guard.url, &guard.user_code) {
                            (Some(_), Some(code)) => format!(
                                "Open the sign-in link and enter code {code}. Sign-in will complete automatically."
                            ),
                            (Some(_), None) if guard.expects_code => {
                                "Open the sign-in link, finish signing in, and paste the code below if prompted."
                                    .to_owned()
                            }
                            (Some(_), None) => {
                                "Open the sign-in link in your browser to finish signing in."
                                    .to_owned()
                            }
                            _ => guard.last_line.clone(),
                        };
                        let _ = tx.send(AuthEvent::Progress {
                            url: guard.url.clone(),
                            user_code: guard.user_code.clone(),
                            instructions,
                            expects_code: guard.expects_code,
                        });
                    }
                }
            }
        })
        .ok()
}

/// Builds the initial [`AuthPrompt`] for an agent that needs sign-in.
pub fn prompt_for(agent: Agent, message: String) -> AuthPrompt {
    AuthPrompt {
        agent: agent.name().to_owned(),
        agent_name: agent.display_name().to_owned(),
        methods: methods_for(agent),
        state: AuthState::Required { message },
    }
}

/// Returns the supported headless sign-in methods for `agent`.
pub fn methods_for(agent: Agent) -> Vec<AuthOption> {
    let api_opt = |env_name: &str, provider: &str| AuthOption {
        id: "api_key".to_owned(),
        name: format!("Use {provider} API Key"),
        description: Some(format!("Saves {env_name} securely on this computer.")),
        kind: AuthMethodKind::ApiKey,
    };
    match agent {
        Agent::Claude => vec![
            AuthOption {
                id: "oauth".to_owned(),
                name: "Sign in with Claude".to_owned(),
                description: Some("Opens Claude sign-in in your browser.".to_owned()),
                kind: AuthMethodKind::OAuth,
            },
            api_opt("ANTHROPIC_API_KEY", "Anthropic"),
        ],
        Agent::Codex => vec![
            AuthOption {
                id: "device_auth".to_owned(),
                name: "Sign in with ChatGPT (Device Code)".to_owned(),
                description: Some("Shows a short code to approve in your browser.".to_owned()),
                kind: AuthMethodKind::DeviceCode,
            },
            api_opt("OPENAI_API_KEY", "OpenAI"),
        ],
        Agent::Copilot => vec![
            AuthOption {
                id: "device_auth".to_owned(),
                name: "Sign in with GitHub (Device Code)".to_owned(),
                description: Some("Shows a one-time GitHub device code.".to_owned()),
                kind: AuthMethodKind::DeviceCode,
            },
            api_opt("GITHUB_TOKEN", "GitHub"),
        ],
        Agent::Gemini => vec![
            AuthOption {
                id: "oauth".to_owned(),
                name: "Sign in with Google".to_owned(),
                description: Some("Opens Google sign-in and accepts the auth code.".to_owned()),
                kind: AuthMethodKind::OAuth,
            },
            api_opt("GEMINI_API_KEY", "Gemini"),
        ],
        Agent::Kimi => vec![
            AuthOption {
                id: "device_auth".to_owned(),
                name: "Sign in with Kimi".to_owned(),
                description: Some("Starts Kimi device-code login.".to_owned()),
                kind: AuthMethodKind::DeviceCode,
            },
            api_opt("KIMI_API_KEY", "Kimi"),
        ],
        Agent::Opencode => vec![
            api_opt("ANTHROPIC_API_KEY", "Anthropic / OpenAI"),
            AuthOption {
                id: "oauth".to_owned(),
                name: "Run OpenCode Login".to_owned(),
                description: Some("Starts opencode auth login on this computer.".to_owned()),
                kind: AuthMethodKind::OAuth,
            },
        ],
        Agent::Pi => vec![api_opt("ANTHROPIC_API_KEY", "Anthropic / OpenAI")],
        Agent::Antigravity => vec![AuthOption {
            id: "oauth".to_owned(),
            name: "Sign in with Google".to_owned(),
            description: Some("Opens Antigravity sign-in.".to_owned()),
            kind: AuthMethodKind::OAuth,
        }],
        Agent::Muse => vec![
            AuthOption {
                id: "oauth".to_owned(),
                name: "Sign in with Muse".to_owned(),
                description: Some("Starts Muse login on this computer.".to_owned()),
                kind: AuthMethodKind::OAuth,
            },
            api_opt("MUSE_API_KEY", "Muse"),
        ],
    }
}
