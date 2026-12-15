//! Cross-platform installation recipes and bounded local runner for ACP
//! coding agents. Every binary download is verified against a pinned SHA-256
//! digest, and npm packages are pinned and installed with `--ignore-scripts`.
//! No unpinned remote install script is ever piped into a shell.

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use sheprd_chat_protocol::{Agent, MAX_AGENT_DETAIL_BYTES};

use super::{Error, Result, search_path};

/// Hard wall-clock cap for one agent install job so a stalled download or
/// package manager never holds a slot indefinitely.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

/// Prefix printed by install scripts to report structured step progress.
const STEP_PREFIX: &str = "SHEPRD_STEP:";

/// Whether Sheprd supports one-click installation of `agent` on a Unix host
/// (Linux x64/arm64 or macOS arm64/x64).
pub fn is_installable_unix(agent: Agent) -> bool {
    matches!(
        agent,
        Agent::Claude
            | Agent::Codex
            | Agent::Copilot
            | Agent::Gemini
            | Agent::Kimi
            | Agent::Opencode
            | Agent::Pi
    )
}

/// Whether Sheprd supports one-click installation of `agent` on the current
/// host platform. On Windows, only the pinned npm-backed agents are supported.
pub fn is_installable(agent: Agent) -> bool {
    #[cfg(windows)]
    {
        matches!(
            agent,
            Agent::Codex | Agent::Copilot | Agent::Gemini | Agent::Opencode | Agent::Pi
        )
    }
    #[cfg(not(windows))]
    {
        is_installable_unix(agent)
    }
}

/// Self-contained POSIX shell script that installs `agent` into `$HOME/.local`
/// without requiring `sudo`. Every native binary (Linux and macOS) is verified
/// against a pinned SHA-256 checksum, and every npm package is pinned and
/// installed with `--ignore-scripts`.
pub fn unix_install_script(agent: Agent) -> Option<String> {
    if !is_installable_unix(agent) {
        return None;
    }
    let preamble = r#"set -eu
export PATH="$HOME/.local/bin:$HOME/.opencode/bin:$HOME/.npm-global/bin:$HOME/.volta/bin:$HOME/.bun/bin:$HOME/.local/share/mise/shims:$HOME/.asdf/shims:/opt/homebrew/bin:/usr/local/bin:$PATH"
mkdir -p "$HOME/.local/bin"
OS="$(uname -s)"
case "$(uname -m)" in
  x86_64|amd64) ARCH="x64" ;;
  aarch64|arm64) ARCH="arm64" ;;
  *) ARCH="" ;;
esac
sha_check() {
  local sha="$1" file="$2"
  if command -v sha256sum >/dev/null 2>&1; then
    printf '%s  %s\n' "$sha" "$file" | sha256sum -c - >/dev/null 2>&1
  elif command -v shasum >/dev/null 2>&1; then
    printf '%s  %s\n' "$sha" "$file" | shasum -a 256 -c - >/dev/null 2>&1
  else
    return 1
  fi
}
fetch_verified() {
  local url="$1" sha="$2" dst="$3"
  [ -n "$sha" ] && curl -fsSL "$url" -o "$dst" && sha_check "$sha" "$dst"
}
ensure_npm() {
  if command -v npm >/dev/null 2>&1; then
    return 0
  fi
  if [ "$OS" = "Linux" ] && [ -n "$ARCH" ]; then
    echo "SHEPRD_STEP:Installing Node.js…"
    local sha tgz
    sha="$( [ "$ARCH" = "x64" ] && echo c54118104acc524633b5abe106bbf44a53126ec8b4e5fa105cb92b5d7de8a1a1 || echo 8bd3dc69eee8f3f226315a80d7d1d4faccf217a4c8fae500168ac2e38f3bdba3 )"
    tgz="$(mktemp)"
    trap 'rm -f "$tgz"' EXIT
    fetch_verified "https://nodejs.org/dist/v22.23.5/node-v22.23.5-linux-${ARCH}.tar.gz" "$sha" "$tgz"
    tar -xzf "$tgz" -C "$HOME/.local" --strip-components=1
    rm -f "$tgz"
    trap - EXIT
    command -v npm >/dev/null 2>&1 && return 0
  fi
  echo "Node.js (npm) is required on this computer to install this agent." >&2
  return 1
}
"#;

    let body = match agent {
        Agent::Claude => {
            r#"echo "SHEPRD_STEP:Installing Claude CLI…"
if ! command -v claude >/dev/null 2>&1; then
  CLAUDE_PLAT=""
  CLAUDE_SHA=""
  if [ "$OS" = "Linux" ] && [ "$ARCH" = "x64" ]; then
    CLAUDE_PLAT="linux-x64"
    CLAUDE_SHA="a2df1f41bb00250992926420d0063f89b127cb81abdd284dbefb80c50ff1d026"
  elif [ "$OS" = "Linux" ] && [ "$ARCH" = "arm64" ]; then
    CLAUDE_PLAT="linux-arm64"
    CLAUDE_SHA="50c305fcb8912851ce774429131d94ed6f84edbe3d8d0ed7a59dade5d893acc0"
  elif [ "$OS" = "Darwin" ] && [ "$ARCH" = "arm64" ]; then
    CLAUDE_PLAT="darwin-arm64"
    CLAUDE_SHA="5b8214f8f082f3187420b27b4063b9b4f4d9412cd66ea436d6d1966ad582700f"
  elif [ "$OS" = "Darwin" ] && [ "$ARCH" = "x64" ]; then
    CLAUDE_PLAT="darwin-x64"
    CLAUDE_SHA="3ceb285194091d45b150561ac5d58ab5a58cddcdc6d086f883039a652c037cfa"
  else
    echo "No pinned Claude binary is available for ${OS}/${ARCH:-unknown}." >&2
    exit 1
  fi
  TMP="$(mktemp)"
  trap 'rm -f "$TMP"' EXIT
  fetch_verified "https://downloads.claude.ai/claude-code-releases/2.1.332/${CLAUDE_PLAT}/claude" "$CLAUDE_SHA" "$TMP"
  install -m 0755 "$TMP" "$HOME/.local/bin/claude"
  rm -f "$TMP"
  trap - EXIT
fi
if command -v npm >/dev/null 2>&1; then
  echo "SHEPRD_STEP:Installing Claude ACP adapter…"
  npm install --ignore-scripts -g --prefix "$HOME/.local" @agentclientprotocol/claude-agent-acp@0.115.0 || true
fi
"#
        }
        Agent::Codex => {
            r#"ensure_npm
echo "SHEPRD_STEP:Installing Codex…"
npm install --ignore-scripts -g --prefix "$HOME/.local" @openai/codex@0.174.0 @agentclientprotocol/codex-acp@2.13.0
"#
        }
        Agent::Copilot => {
            r#"ensure_npm
echo "SHEPRD_STEP:Installing GitHub Copilot CLI…"
npm install --ignore-scripts -g --prefix "$HOME/.local" @github/copilot@1.0.121
"#
        }
        Agent::Gemini => {
            r#"ensure_npm
echo "SHEPRD_STEP:Installing Gemini CLI…"
npm install --ignore-scripts -g --prefix "$HOME/.local" @google/gemini-cli@0.72.0
"#
        }
        Agent::Pi => {
            r#"ensure_npm
echo "SHEPRD_STEP:Installing Pi…"
npm install --ignore-scripts -g --prefix "$HOME/.local" @mariozechner/pi-coding-agent@0.73.1 pi-acp@0.0.35
"#
        }
        Agent::Opencode => {
            r#"echo "SHEPRD_STEP:Installing OpenCode…"
if ! command -v opencode >/dev/null 2>&1; then
  TMP="$(mktemp)"
  trap 'rm -f "$TMP"' EXIT
  if [ "$OS" = "Linux" ] && [ "$ARCH" = "x64" ]; then
    fetch_verified "https://github.com/anomalyco/opencode/releases/download/v2.4.5/opencode-linux-x64.tar.gz" "51a439e5522d4dd05c2ac8e97cf3cfddeffdc3d4116f644acb901741d940fdff" "$TMP"
    tar -xzf "$TMP" -C "$HOME/.local/bin" opencode
  elif [ "$OS" = "Linux" ] && [ "$ARCH" = "arm64" ]; then
    fetch_verified "https://github.com/anomalyco/opencode/releases/download/v2.4.5/opencode-linux-arm64.tar.gz" "d9728b00903624972871c9c19d5c66a1851f8499d532c93666acf5a465454a5e" "$TMP"
    tar -xzf "$TMP" -C "$HOME/.local/bin" opencode
  elif [ "$OS" = "Darwin" ] && [ "$ARCH" = "arm64" ]; then
    fetch_verified "https://github.com/anomalyco/opencode/releases/download/v2.4.5/opencode-darwin-arm64.zip" "97077ee772f5ec5f6a5ab9c8365b1022c3fe83368f4aec83d38eb544dfb3400e" "$TMP"
    unzip -o -j "$TMP" opencode -d "$HOME/.local/bin" >/dev/null
    chmod 0755 "$HOME/.local/bin/opencode"
  elif [ "$OS" = "Darwin" ] && [ "$ARCH" = "x64" ]; then
    fetch_verified "https://github.com/anomalyco/opencode/releases/download/v2.4.5/opencode-darwin-x64.zip" "22dd67fc7d02acae1e9d0a3241fc39212aad43357bfee97bd2344f8da2bf1c86" "$TMP"
    unzip -o -j "$TMP" opencode -d "$HOME/.local/bin" >/dev/null
    chmod 0755 "$HOME/.local/bin/opencode"
  else
    echo "No pinned OpenCode binary is available for ${OS}/${ARCH:-unknown}." >&2
    exit 1
  fi
  rm -f "$TMP"
  trap - EXIT
fi
"#
        }
        Agent::Kimi => {
            r#"echo "SHEPRD_STEP:Installing Kimi CLI…"
if ! command -v uv >/dev/null 2>&1; then
  UV_TRIPLE=""
  UV_SHA=""
  if [ "$OS" = "Linux" ] && [ "$ARCH" = "x64" ]; then
    UV_TRIPLE="x86_64-unknown-linux-gnu"
    UV_SHA="f5721ccf97321af0b405ca7d615a830a332848e3dfb293bcd93e95c829ab37a9"
  elif [ "$OS" = "Linux" ] && [ "$ARCH" = "arm64" ]; then
    UV_TRIPLE="aarch64-unknown-linux-gnu"
    UV_SHA="0fde2c32458c8679c6abfd391a99a3c313527d777859ac2331aa9882bff0aa9e"
  elif [ "$OS" = "Darwin" ] && [ "$ARCH" = "arm64" ]; then
    UV_TRIPLE="aarch64-apple-darwin"
    UV_SHA="9e859ab62a9ad9a37ad8f33bb6982fd1529f1d6cd166355b77eb30fec703a5e5"
  elif [ "$OS" = "Darwin" ] && [ "$ARCH" = "x64" ]; then
    UV_TRIPLE="x86_64-apple-darwin"
    UV_SHA="3d03adbdd9f943190a6cc21042396d084f5389a2f2fdeea947616ed8f39d90f5"
  else
    echo "No pinned uv binary is available for ${OS}/${ARCH:-unknown}." >&2
    exit 1
  fi
  echo "SHEPRD_STEP:Installing uv…"
  TMP="$(mktemp)"
  trap 'rm -f "$TMP"' EXIT
  fetch_verified "https://github.com/astral-sh/uv/releases/download/0.13.13/uv-${UV_TRIPLE}.tar.gz" "$UV_SHA" "$TMP"
  tar -xzf "$TMP" -C "$HOME/.local/bin" --strip-components=1
  rm -f "$TMP"
  trap - EXIT
fi
uv tool install --python 3.12 'kimi-cli==1.52.0'
"#
        }
        Agent::Antigravity | Agent::Muse => return None,
    };

    Some(format!("{preamble}{body}"))
}

/// Runs the local installation for `agent` synchronously on the calling worker
/// thread, reporting live step labels via `on_step`.
pub fn install_agent_local(
    agent: Agent,
    on_step: impl Fn(String) + Send + Sync + 'static,
) -> Result<()> {
    if !is_installable(agent) {
        return Err(Error::CannotInstall(agent.name()));
    }
    let home = std::env::home_dir();
    let path = search_path(std::env::var_os("PATH").as_deref(), home.as_deref());

    #[cfg(unix)]
    let mut cmd = {
        let script = unix_install_script(agent).ok_or(Error::CannotInstall(agent.name()))?;
        let mut cmd = crate::new_command("/bin/sh");
        cmd.arg("-c").arg(script);
        cmd
    };

    #[cfg(windows)]
    let mut cmd = {
        let packages: &[&str] = match agent {
            Agent::Codex => &[
                "@openai/codex@0.174.0",
                "@agentclientprotocol/codex-acp@2.13.0",
            ],
            Agent::Copilot => &["@github/copilot@1.0.121"],
            Agent::Gemini => &["@google/gemini-cli@0.72.0"],
            Agent::Pi => &["@mariozechner/pi-coding-agent@0.73.1", "pi-acp@0.0.35"],
            Agent::Opencode => &["opencode-ai@1.19.6"],
            Agent::Claude | Agent::Kimi | Agent::Antigravity | Agent::Muse => {
                return Err(Error::CannotInstall(agent.name()));
            }
        };
        let mut cmd = crate::new_command("npm");
        cmd.args(["install", "--ignore-scripts", "-g"])
            .args(packages);
        cmd
    };

    crate::login_env::apply(&mut cmd);
    cmd.env("PATH", &path).env("NO_COLOR", "1");

    on_step(format!("Installing {}…", agent.display_name()));
    run_bounded_command(cmd, agent.name(), INSTALL_TIMEOUT, on_step)
}

/// Runs `cmd` in its own process group (on Unix) with a hard wall-clock timeout
/// so any stalled child process tree is killed cleanly without leaving stdout
/// or stderr reader threads blocked.
pub(crate) fn run_bounded_command(
    mut cmd: Command,
    program_label: &str,
    timeout: Duration,
    on_step: impl Fn(String) + Send + Sync + 'static,
) -> Result<()> {
    cmd.stdin(Stdio::null())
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

    let child_id = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let last_error = Arc::new(Mutex::new(String::new()));
    let step_cb = Arc::new(on_step);

    let (out_handle, out_done) = match stdout {
        Some(stream) => {
            let cb = Arc::clone(&step_cb);
            let err_tail = Arc::clone(&last_error);
            let (tx, rx) = mpsc::sync_channel(1);
            let handle = thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let trimmed = line.trim();
                    if let Some(step) = trimmed.strip_prefix(STEP_PREFIX) {
                        let msg = step.trim();
                        if !msg.is_empty() {
                            cb(msg.to_owned());
                        }
                    } else if !trimmed.is_empty() {
                        let mut guard = err_tail.lock().unwrap_or_else(PoisonError::into_inner);
                        *guard = trimmed.chars().take(MAX_AGENT_DETAIL_BYTES).collect();
                    }
                    line.clear();
                }
                let _ = tx.send(());
            });
            (Some(handle), Some(rx))
        }
        None => (None, None),
    };

    let (err_handle, err_done) = match stderr {
        Some(stream) => {
            let err_tail = Arc::clone(&last_error);
            let (tx, rx) = mpsc::sync_channel(1);
            let handle = thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        let mut guard = err_tail.lock().unwrap_or_else(PoisonError::into_inner);
                        *guard = trimmed.chars().take(MAX_AGENT_DETAIL_BYTES).collect();
                    }
                    line.clear();
                }
                let _ = tx.send(());
            });
            (Some(handle), Some(rx))
        }
        None => (None, None),
    };

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() >= deadline => {
                kill_process_tree(&mut child);
                break Err(Error::InstallTimedOut(timeout.as_secs()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(source) => {
                kill_process_tree(&mut child);
                break Err(Error::Spawn {
                    program: program_label.to_owned(),
                    source,
                });
            }
        }
    };

    let exit = match status {
        Ok(exit) => exit,
        Err(error) => {
            // Process tree was killed; detach reader threads if any grandchild
            // outside the process group somehow inherited a pipe fd so we never
            // stall an install slot.
            drop(out_handle);
            drop(err_handle);
            return Err(error);
        }
    };

    // Keep the wall-clock deadline active while draining stdout/stderr so a
    // wrapper that exits while a background grandchild holds a pipe open cannot
    // leave the caller stuck until restart.
    for done in [out_done, err_done].into_iter().flatten() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if matches!(
            done.recv_timeout(remaining),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            kill_process_group_id(child_id);
            drop(out_handle);
            drop(err_handle);
            return Err(Error::InstallTimedOut(timeout.as_secs()));
        }
    }

    if let Some(h) = out_handle {
        let _ = h.join();
    }
    if let Some(h) = err_handle {
        let _ = h.join();
    }

    if exit.success() {
        Ok(())
    } else {
        let detail = last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let message = if detail.is_empty() {
            format!("exited with status {}", exit.code().unwrap_or(-1))
        } else {
            detail
        };
        Err(Error::InstallFailed(message))
    }
}

fn kill_process_group_id(child_id: u32) {
    #[cfg(unix)]
    if let Ok(raw) = i32::try_from(child_id)
        && let Some(pid) = rustix::process::Pid::from_raw(raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    #[cfg(not(unix))]
    let _ = child_id;
}

fn kill_process_tree(child: &mut std::process::Child) {
    kill_process_group_id(child.id());
    let _ = child.kill();
    let _ = child.wait();
}
