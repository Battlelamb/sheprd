//! Automatic and on-demand updates for installed coding agent CLIs.
//!
//! Each installed CLI is updated through the mechanism that owns it:
//! - Node package managers (`npm`, `bun`, `pnpm`) with `--ignore-scripts`
//!   (and `volta` for manual user-triggered updates only, since Volta has no
//!   `--ignore-scripts` flag)
//! - Homebrew formulae and casks via `brew upgrade` (manual user-triggered
//!   updates only, since Homebrew executes Ruby formula/cask code)
//! - `mise` tools (when unpinned / `latest`) via `mise upgrade`, resolving
//!   shims through `mise which` and never falling back to a self-updater when
//!   mise ownership cannot be resolved
//! - `uv` tools via `uv tool install <package>@latest` (manual user-triggered
//!   updates only, since `uv` can execute Python sdist build backends and
//!   replaces pinned requirements)
//! - Standalone binaries via their built-in `update` / `upgrade` subcommand
//!   (`agy update`, `claude update`, `codex update`, `opencode upgrade`,
//!   `pi update --self`, `copilot update`, `muse update`).
//!
//! No remote shell script is ever downloaded or piped into a shell.

mod plan;

use std::{
    ffi::OsStr,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use sheprd_chat_protocol::Agent;

use super::{Error, Result, install};

pub use plan::{
    MiseTool, PlanInputs, binary_name, detect_update_plan_local, effective_search_path,
    find_agent_binary, installed_local_agents, npm_package, parse_mise_ls_json, plan_for_paths,
    resolve_npm_launcher,
};

/// Hard wall-clock cap for updating one CLI.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(180);

/// Short wall-clock cap for read-only metadata probes (`--version`, `mise ls`, `mise which`).
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Cap for captured `--version` / `mise which` output.
pub(super) const MAX_VERSION_BYTES: usize = 1024;

/// Cap for the normalized single-line version string reported to callers.
const MAX_VERSION_DISPLAY_CHARS: usize = 96;

/// Whether an update was triggered automatically in the background or manually
/// by the user.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateMode {
    /// Periodic background auto-update: only uses channels that do not execute
    /// arbitrary third-party install-time scripts.
    Background,
    /// Explicit user-triggered update from Settings or the user's shell.
    Manual,
}

/// How an installed coding agent CLI will be updated.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateMethod {
    Bun {
        package: String,
    },
    HomebrewCask {
        cask: String,
    },
    HomebrewFormula {
        formula: String,
    },
    Mise {
        tool: String,
    },
    Npm {
        package: String,
        prefix: Option<PathBuf>,
    },
    Pnpm {
        package: String,
    },
    SelfUpdate {
        program: PathBuf,
        args: Vec<String>,
    },
    UvTool {
        package: String,
    },
    Volta {
        package: String,
    },
}

impl UpdateMethod {
    /// Short, stable label naming the update channel for logs, status, and JSON.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Bun { .. } => "bun",
            Self::HomebrewCask { .. } | Self::HomebrewFormula { .. } => "homebrew",
            Self::Mise { .. } => "mise",
            Self::Npm { .. } => "npm",
            Self::Pnpm { .. } => "pnpm",
            Self::SelfUpdate { .. } => "self-update",
            Self::UvTool { .. } => "uv",
            Self::Volta { .. } => "volta",
        }
    }

    /// Whether this update channel is safe to run unattended in the background.
    ///
    /// Homebrew executes Ruby formula/cask code, Volta has no `--ignore-scripts`
    /// flag, and `uv tool install` can execute Python sdist build backends (and
    /// replaces pinned requirements such as Sheprd's `kimi-cli==1.52.0` install),
    /// so all three stay manual-only until the user clicks Update.
    pub fn allows_background_auto_update(&self) -> bool {
        match self {
            Self::HomebrewCask { .. }
            | Self::HomebrewFormula { .. }
            | Self::UvTool { .. }
            | Self::Volta { .. } => false,
            Self::Bun { .. }
            | Self::Mise { .. }
            | Self::Npm { .. }
            | Self::Pnpm { .. }
            | Self::SelfUpdate { .. } => true,
        }
    }
}

/// Resolved update plan for one installed agent CLI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdatePlan {
    pub agent: Agent,
    pub binary: PathBuf,
    pub method: UpdateMethod,
}

/// Why an agent CLI was skipped instead of updated.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SkipReason {
    /// This package manager executes install-time scripts and is restricted to
    /// manual user-triggered updates.
    ManualOnly { method: &'static str },
    /// The agent CLI is not installed on this host.
    NotInstalled,
    /// `mise` manages this tool with an explicit pinned version (not `latest`).
    PinnedInMise { tool: String, version: String },
    /// Binary appears to be managed by `mise`, but tool ownership / pin state
    /// could not be verified, so self-update is skipped to avoid bypassing pins.
    UnresolvedMise,
    /// The agent was installed through an unknown or unsupported method with no
    /// built-in self-updater.
    Unsupported,
}

/// Result of running an update check/upgrade for one agent CLI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateOutcome {
    /// The CLI was upgraded to a different version.
    Updated {
        agent: Agent,
        previous: Option<String>,
        current: Option<String>,
        method: UpdateMethod,
    },
    /// The CLI ran its updater and stayed at the same version.
    UpToDate {
        agent: Agent,
        version: Option<String>,
        method: UpdateMethod,
    },
    /// The CLI was not updated for a non-error reason.
    Skipped { agent: Agent, reason: SkipReason },
}

/// Updates one installed agent CLI on the local machine synchronously on the
/// calling worker thread in [`UpdateMode::Manual`], reporting progress labels
/// via `on_step`.
pub fn update_agent_local(
    agent: Agent,
    on_step: impl Fn(String) + Send + Sync + 'static,
) -> Result<UpdateOutcome> {
    update_agent_local_with_mode(agent, UpdateMode::Manual, on_step)
}

/// Updates one installed agent CLI on the local machine synchronously on the
/// calling worker thread using `mode` (`Background` skips script-executing
/// managers such as Homebrew and Volta; `Manual` runs them when clicked).
pub fn update_agent_local_with_mode(
    agent: Agent,
    mode: UpdateMode,
    on_step: impl Fn(String) + Send + Sync + 'static,
) -> Result<UpdateOutcome> {
    let (path, home) = effective_search_path();
    let plan = match plan::detect_update_plan_with_path(agent, path.as_os_str(), home.as_deref()) {
        Ok(plan) => plan,
        Err(reason) => return Ok(UpdateOutcome::Skipped { agent, reason }),
    };

    if mode == UpdateMode::Background && !plan.method.allows_background_auto_update() {
        return Ok(UpdateOutcome::Skipped {
            agent,
            reason: SkipReason::ManualOnly {
                method: plan.method.label(),
            },
        });
    }

    let previous = probe_version(&plan.binary, Some(path.as_os_str()));
    on_step(format!("Updating {}…", agent.display_name()));

    let cmd = build_update_command(&plan, path.as_os_str());
    install::run_bounded_command(cmd, agent.name(), UPDATE_TIMEOUT, on_step).map_err(|err| {
        match err {
            Error::InstallFailed(msg) => Error::UpdateFailed(msg),
            Error::InstallTimedOut(secs) => Error::UpdateTimedOut(secs),
            other => other,
        }
    })?;

    // Re-locate the binary after updating in case a package manager or mise
    // switched symlinks or install paths.
    let updated_binary =
        find_agent_binary(agent, Some(path.as_os_str()), home.as_deref()).unwrap_or(plan.binary);
    let current = probe_version(&updated_binary, Some(path.as_os_str()));

    if current.is_some() && current != previous {
        Ok(UpdateOutcome::Updated {
            agent,
            previous,
            current,
            method: plan.method,
        })
    } else {
        Ok(UpdateOutcome::UpToDate {
            agent,
            version: current.or(previous),
            method: plan.method,
        })
    }
}

/// Probes the installed CLI version string (first non-empty trimmed line of
/// `<binary> --version`), bounded in time and output size.
pub fn probe_version(binary: &Path, path: Option<&OsStr>) -> Option<String> {
    let mut cmd = crate::new_command(binary);
    cmd.arg("--version");
    crate::login_env::apply(&mut cmd);
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    cmd.env("NO_COLOR", "1");
    let raw = run_capture_bounded(cmd, PROBE_TIMEOUT, MAX_VERSION_BYTES)?;
    normalize_version_output(&raw)
}

/// POSIX shell fragment that resolves mise ownership and pins for `$REAL`.
const REMOTE_MISE_UPGRADE_SH: &str = r#"if [ "$IS_MISE" = "1" ]; then
  if ! command -v mise >/dev/null 2>&1; then
    echo "Managed by mise; could not verify version pin." >&2
    exit 1
  fi
  MISE_JSON="$(mise ls --current --json 2>/dev/null || true)"
  MISE_RESULT=""
  if [ -n "$MISE_JSON" ]; then
    if command -v python3 >/dev/null 2>&1; then
      MISE_RESULT="$(printf '%s\n' "$MISE_JSON" | SHEPRD_REAL="$REAL" python3 -c '
import json, os, sys
real = os.path.realpath(os.environ.get("SHEPRD_REAL", ""))
try:
    data = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for tool, entries in data.items():
    for entry in entries:
        if not entry.get("installed"):
            continue
        ip = entry.get("install_path") or ""
        if not ip:
            continue
        ip_real = os.path.realpath(ip)
        if real == ip_real or real.startswith(ip_real + os.sep):
            req = (entry.get("requested_version") or "").strip()
            if req and req != "latest":
                print("PINNED:" + tool + ":" + req)
            else:
                print("UPGRADE:" + tool)
            sys.exit(0)
')"
    elif command -v node >/dev/null 2>&1; then
      MISE_RESULT="$(printf '%s\n' "$MISE_JSON" | SHEPRD_REAL="$REAL" node -e '
const fs = require("fs"), path = require("path");
const real = (() => { try { return fs.realpathSync(process.env.SHEPRD_REAL || ""); } catch { return process.env.SHEPRD_REAL || ""; } })();
let raw = "";
process.stdin.on("data", c => raw += c);
process.stdin.on("end", () => {
  try {
    const data = JSON.parse(raw);
    for (const [tool, entries] of Object.entries(data)) {
      for (const entry of entries || []) {
        if (!entry || !entry.installed || !entry.install_path) continue;
        const ip = (() => { try { return fs.realpathSync(entry.install_path); } catch { return entry.install_path; } })();
        if (real === ip || real.startsWith(ip + path.sep)) {
          const req = String(entry.requested_version || "").trim();
          if (req && req !== "latest") {
            console.log("PINNED:" + tool + ":" + req);
          } else {
            console.log("UPGRADE:" + tool);
          }
          process.exit(0);
        }
      }
    }
  } catch {}
});
')"
    fi
  fi
  case "$MISE_RESULT" in
    UPGRADE:*)
      TOOL="${MISE_RESULT#UPGRADE:}"
      exec mise upgrade "$TOOL"
      ;;
    PINNED:*)
      REST="${MISE_RESULT#PINNED:}"
      echo "Pinned in mise ($REST); skipping automatic upgrade." >&2
      exit 1
      ;;
    *)
      echo "Managed by mise; could not verify version pin." >&2
      exit 1
      ;;
  esac
fi"#;

/// Builds a bounded POSIX shell script that updates `agent` on a remote Unix
/// host without piping any remote installer into a shell.
pub fn unix_update_script(agent: Agent) -> Option<String> {
    let bin = binary_name(agent);
    let npm_pkg = npm_package(agent).unwrap_or("");
    let self_cmd = match agent {
        Agent::Antigravity | Agent::Claude | Agent::Codex | Agent::Copilot | Agent::Muse => {
            "\"$BIN\" update".to_owned()
        }
        Agent::Opencode => "\"$BIN\" upgrade".to_owned(),
        Agent::Pi => "\"$BIN\" update --self".to_owned(),
        Agent::Kimi => "uv tool install kimi-cli@latest".to_owned(),
        Agent::Gemini => String::new(),
    };

    Some(format!(
        r#"set -eu
export PATH="$HOME/.local/bin:$HOME/.opencode/bin:$HOME/.npm-global/bin:$HOME/.volta/bin:$HOME/.bun/bin:$HOME/.local/share/mise/shims:$HOME/.asdf/shims:/opt/homebrew/bin:/usr/local/bin:$PATH"
export NO_COLOR=1
export CI=1
BIN="$(command -v {bin} 2>/dev/null || true)"
if [ -z "$BIN" ]; then
  echo "{display} is not installed on this host." >&2
  exit 1
fi
REAL="$BIN"
if command -v readlink >/dev/null 2>&1; then
  RESOLVED="$(readlink -f "$BIN" 2>/dev/null || true)"
  [ -n "$RESOLVED" ] && REAL="$RESOLVED"
fi
IS_MISE=0
case "$BIN" in
  */mise/shims/*) IS_MISE=1 ;;
esac
case "$REAL" in
  */mise/installs/*|*/mise) IS_MISE=1 ;;
esac
if [ "$IS_MISE" = "1" ] && command -v mise >/dev/null 2>&1; then
  MISE_BIN="$(mise which {bin} 2>/dev/null || true)"
  if [ -n "$MISE_BIN" ]; then
    REAL="$MISE_BIN"
    if command -v readlink >/dev/null 2>&1; then
      RESOLVED="$(readlink -f "$MISE_BIN" 2>/dev/null || true)"
      [ -n "$RESOLVED" ] && REAL="$RESOLVED"
    fi
  fi
fi
echo "SHEPRD_STEP:Updating {display}…"
NPM_PKG="{npm_pkg}"
if [ "{agent_id}" != "claude" ] && [ -n "$NPM_PKG" ] && echo "$REAL" | grep -q "node_modules/"; then
  case "$REAL" in
    *"/.bun/"*) exec bun update --ignore-scripts -g "$NPM_PKG" ;;
    *"/pnpm/"*|*"/pnpm-global/"*) exec pnpm add --ignore-scripts -g "${{NPM_PKG}}@latest" ;;
    *"/.volta/"*) exec volta install "${{NPM_PKG}}@latest" ;;
    *"/lib/node_modules/"*)
      PREFIX="${{REAL%%/lib/node_modules/*}}"
      exec npm install --ignore-scripts -g --prefix "$PREFIX" "${{NPM_PKG}}@latest"
      ;;
    *) exec npm install --ignore-scripts -g "${{NPM_PKG}}@latest" ;;
  esac
fi
if [ "{agent_id}" = "claude" ] && echo "$REAL" | grep -q "node_modules/"; then
  exec "$BIN" update
fi
{mise_upgrade}
case "$REAL" in
  *"/Cellar/"*)
    REST="${{REAL#*/Cellar/}}"
    FORMULA="${{REST%%/*}}"
    exec brew upgrade "$FORMULA"
    ;;
  *"/Caskroom/"*)
    REST="${{REAL#*/Caskroom/}}"
    CASK="${{REST%%/*}}"
    exec brew upgrade --cask "$CASK"
    ;;
  *"/uv/tools/"*)
    REST="${{REAL#*/uv/tools/}}"
    PKG="${{REST%%/*}}"
    exec uv tool install "${{PKG}}@latest"
    ;;
esac
if [ -n '{self_cmd}' ]; then
  exec {self_cmd}
fi
echo "No automatic update method available for {display} at $REAL." >&2
exit 1
"#,
        bin = bin,
        display = agent.display_name(),
        agent_id = agent.name(),
        npm_pkg = npm_pkg,
        mise_upgrade = REMOTE_MISE_UPGRADE_SH,
        self_cmd = self_cmd,
    ))
}

/// Resolves a package-manager executable on `path`, preferring `.exe`/`.cmd`/`.bat`
/// launchers on Windows so bare names like `npm` or `pnpm` launch `npm.cmd` /
/// `pnpm.cmd` instead of failing in `CreateProcessW`.
pub(super) fn resolve_manager_program(tool: &str, path: &OsStr, is_windows: bool) -> PathBuf {
    let extensions: &[&str] = if is_windows {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(path) {
        for ext in extensions {
            let candidate = dir.join(format!("{tool}{ext}"));
            if candidate.is_file() {
                #[cfg(unix)]
                if !is_windows {
                    use std::os::unix::fs::PermissionsExt;
                    let is_exec = std::fs::metadata(&candidate)
                        .is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0);
                    if !is_exec {
                        continue;
                    }
                }
                return candidate;
            }
        }
    }
    if is_windows && matches!(tool, "npm" | "pnpm") {
        PathBuf::from(format!("{tool}.cmd"))
    } else {
        PathBuf::from(tool)
    }
}

pub(super) fn build_update_command(plan: &UpdatePlan, path: &OsStr) -> Command {
    let manager =
        |tool: &str| crate::new_command(resolve_manager_program(tool, path, cfg!(windows)));
    let mut cmd = match &plan.method {
        UpdateMethod::SelfUpdate { program, args } => {
            let mut c = crate::new_command(program);
            c.args(args);
            c
        }
        UpdateMethod::Npm { package, prefix } => {
            let mut c = manager("npm");
            c.args(["install", "--ignore-scripts", "-g"]);
            if let Some(prefix) = prefix {
                c.arg("--prefix").arg(prefix);
            }
            c.arg(format!("{package}@latest"));
            c
        }
        UpdateMethod::Bun { package } => {
            let mut c = manager("bun");
            c.args(["update", "--ignore-scripts", "-g", package]);
            c
        }
        UpdateMethod::Pnpm { package } => {
            let mut c = manager("pnpm");
            c.args([
                "add",
                "--ignore-scripts",
                "-g",
                &format!("{package}@latest"),
            ]);
            c
        }
        UpdateMethod::Volta { package } => {
            let mut c = manager("volta");
            c.args(["install", &format!("{package}@latest")]);
            c
        }
        UpdateMethod::HomebrewFormula { formula } => {
            let mut c = manager("brew");
            c.args(["upgrade", formula]);
            c
        }
        UpdateMethod::HomebrewCask { cask } => {
            let mut c = manager("brew");
            c.args(["upgrade", "--cask", cask]);
            c
        }
        UpdateMethod::Mise { tool } => {
            let mut c = manager("mise");
            c.args(["upgrade", tool]);
            c
        }
        UpdateMethod::UvTool { package } => {
            // `uv tool upgrade` preserves pinned requirements from `uv-receipt.toml`
            // (such as Sheprd's initial `kimi-cli==1.52.0` install). Reinstalling
            // `<package>@latest` replaces the saved pin and advances to latest.
            let mut c = manager("uv");
            c.args(["tool", "install", &format!("{package}@latest")]);
            c
        }
    };
    crate::login_env::apply(&mut cmd);
    cmd.env("PATH", path).env("NO_COLOR", "1").env("CI", "1");
    cmd
}

fn normalize_version_output(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let trimmed: String = line.chars().take(MAX_VERSION_DISPLAY_CHARS).collect();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Runs `cmd` and captures up to `max_bytes` from stdout within a single
/// wall-clock `timeout` covering both process exit and pipe drainage, so a
/// wrapper that leaves a background grandchild holding stdout open cannot stall
/// the caller.
pub(super) fn run_capture_bounded(
    mut cmd: Command,
    timeout: Duration,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().ok()?;
    let child_id = child.id();
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::sync_channel(1);
    let _reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(max_bytes as u64).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                kill_tree(&mut child);
                break None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                kill_tree(&mut child);
                break None;
            }
        }
    };

    let status = status?;
    if !status.success() {
        kill_process_group_id(child_id);
        return None;
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(remaining) {
        Ok(buf) => Some(buf),
        Err(_) => {
            kill_process_group_id(child_id);
            None
        }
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

fn kill_tree(child: &mut std::process::Child) {
    kill_process_group_id(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
