//! Automatic and on-demand updates for installed coding agent CLIs.
//!
//! Each installed CLI is updated through the mechanism that owns it:
//! - Homebrew formulae and casks via `brew upgrade`
//! - `mise` tools (when unpinned / `latest`) via `mise upgrade`
//! - `uv` tools via `uv tool upgrade`
//! - Node package managers (`npm`, `bun`, `pnpm`, `volta`) via their upgrade
//!   command in the owning prefix (with `--ignore-scripts` for `npm`)
//! - Standalone binaries via their built-in `update` / `upgrade` subcommand
//!   (`agy update`, `claude update`, `codex update`, `opencode upgrade`,
//!   `pi update --self`, `copilot update`, `muse update`).
//!
//! No remote shell script is ever downloaded or piped into a shell.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::Deserialize;
use sheprd_chat_protocol::Agent;

use super::{Error, Result, find_program, install, search_path};

/// Hard wall-clock cap for updating one CLI.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(180);

/// Short wall-clock cap for read-only metadata probes (`--version`, `mise ls`).
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Cap for captured `--version` output.
const MAX_VERSION_BYTES: usize = 1024;

/// Cap for captured `mise ls --current --json` output.
const MAX_MISE_JSON_BYTES: usize = 512 * 1024;

/// Cap for the normalized single-line version string reported to callers.
const MAX_VERSION_DISPLAY_CHARS: usize = 96;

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
    /// The agent CLI is not installed on this host.
    NotInstalled,
    /// `mise` manages this tool with an explicit pinned version (not `latest`).
    PinnedInMise { tool: String, version: String },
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

/// One tool entry parsed from `mise ls --current --json`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MiseTool {
    pub tool: String,
    pub install_path: PathBuf,
    pub requested_version: Option<String>,
}

/// Primary CLI binary name for `agent`.
pub fn binary_name(agent: Agent) -> &'static str {
    match agent {
        Agent::Antigravity => "agy",
        Agent::Claude => "claude",
        Agent::Codex => "codex",
        Agent::Copilot => "copilot",
        Agent::Gemini => "gemini",
        Agent::Kimi => "kimi",
        Agent::Muse => "muse",
        Agent::Opencode => "opencode",
        Agent::Pi => "pi",
    }
}

/// Canonical npm package name for agents distributed through npm.
pub fn npm_package(agent: Agent) -> Option<&'static str> {
    match agent {
        Agent::Claude => Some("@anthropic-ai/claude-code"),
        Agent::Codex => Some("@openai/codex"),
        Agent::Copilot => Some("@github/copilot"),
        Agent::Gemini => Some("@google/gemini-cli"),
        Agent::Opencode => Some("opencode-ai"),
        Agent::Pi => Some("@mariozechner/pi-coding-agent"),
        Agent::Antigravity | Agent::Kimi | Agent::Muse => None,
    }
}

/// Built-in self-update arguments when the CLI binary supports updating itself.
fn self_update_args(agent: Agent) -> Option<&'static [&'static str]> {
    match agent {
        Agent::Antigravity | Agent::Claude | Agent::Codex | Agent::Copilot | Agent::Muse => {
            Some(&["update"])
        }
        Agent::Opencode => Some(&["upgrade"]),
        Agent::Pi => Some(&["update", "--self"]),
        Agent::Gemini | Agent::Kimi => None,
    }
}

/// Standalone Antigravity CLI directories preferred over an IDE launcher named
/// `agy` elsewhere on `PATH` (matching `sheprd-acp`'s binary lookup).
fn antigravity_preferred_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut preferred = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            preferred.push(local.join("agy").join("bin"));
        } else if let Some(home) = home {
            preferred.push(home.join("AppData").join("Local").join("agy").join("bin"));
        }
    }
    #[cfg(not(windows))]
    if let Some(home) = home {
        preferred.push(home.join(".local/bin"));
    }
    #[cfg(target_os = "macos")]
    preferred.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    preferred
}

/// Locates the executable for `agent` in `path`.
pub fn find_agent_binary(
    agent: Agent,
    path: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let path = path?;
    if agent == Agent::Antigravity {
        let directories: Vec<PathBuf> = std::env::split_paths(path).collect();
        let preferred = antigravity_preferred_dirs(home);
        let ordered: Vec<PathBuf> = preferred
            .iter()
            .filter(|dir| directories.contains(dir))
            .cloned()
            .chain(
                directories
                    .iter()
                    .filter(|dir| !preferred.contains(dir))
                    .cloned(),
            )
            .collect();
        let joined = std::env::join_paths(ordered).ok()?;
        return find_program("agy", Some(joined.as_os_str()));
    }
    find_program(binary_name(agent), Some(path))
}

/// Builds the local `PATH` used to discover and run CLI updaters.
pub fn effective_search_path() -> (std::ffi::OsString, Option<PathBuf>) {
    let home = std::env::home_dir();
    let base = search_path(std::env::var_os("PATH").as_deref(), home.as_deref());
    #[cfg(windows)]
    {
        let mut dirs: Vec<PathBuf> = std::env::split_paths(&base).collect();
        for dir in antigravity_preferred_dirs(home.as_deref()) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        let joined = std::env::join_paths(dirs).unwrap_or(base);
        (joined, home)
    }
    #[cfg(not(windows))]
    {
        (base, home)
    }
}

/// Returns every built-in agent whose CLI binary is currently installed on this
/// host, in [`Agent::ALL`] order.
pub fn installed_local_agents() -> Vec<Agent> {
    let (path, home) = effective_search_path();
    Agent::ALL
        .iter()
        .copied()
        .filter(|agent| {
            find_agent_binary(*agent, Some(path.as_os_str()), home.as_deref()).is_some()
        })
        .collect()
}

/// Determines the update plan for `agent` given its discovered `binary` path,
/// symlink-resolved `canonical` path, active `mise` tools, and whether `uv` is
/// installed.
pub fn plan_for_paths(
    agent: Agent,
    binary: PathBuf,
    canonical: &Path,
    mise_tools: &[MiseTool],
    has_uv: bool,
) -> std::result::Result<UpdatePlan, SkipReason> {
    // 1. Node package managers (checked before `mise` because npm globals
    //    installed under mise's Node live inside `mise/installs/node/.../node_modules/`).
    if let Some((prefix, package)) = detect_node_modules(canonical)
        && npm_package(agent).is_some_and(|expected| expected == package)
    {
        // Claude Code's own `claude update` handles npm upgrades cleanly,
        // including its postinstall native binary setup.
        if agent == Agent::Claude {
            return Ok(UpdatePlan {
                agent,
                method: UpdateMethod::SelfUpdate {
                    program: binary.clone(),
                    args: vec!["update".to_owned()],
                },
                binary,
            });
        }
        let method = if path_has_sequence(canonical, &[".bun", "install", "global"])
            || path_has_component(canonical, ".bun")
        {
            UpdateMethod::Bun { package }
        } else if path_has_component(canonical, "pnpm")
            || path_has_component(canonical, "pnpm-global")
        {
            UpdateMethod::Pnpm { package }
        } else if path_has_component(canonical, ".volta") {
            UpdateMethod::Volta { package }
        } else {
            UpdateMethod::Npm { package, prefix }
        };
        return Ok(UpdatePlan {
            agent,
            binary,
            method,
        });
    }

    // 2. Homebrew formulae and casks.
    if let Some(formula) = extract_component_after(canonical, "Cellar") {
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::HomebrewFormula { formula },
        });
    }
    if let Some(cask) = extract_component_after(canonical, "Caskroom") {
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::HomebrewCask { cask },
        });
    }

    // 3. `uv tool` installs (e.g. Kimi CLI).
    if let Some(package) = extract_uv_tool(canonical) {
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::UvTool { package },
        });
    }

    // 4. `mise`-managed standalone tools (respecting explicit version pins).
    if (path_has_sequence(canonical, &["mise", "installs"])
        || path_has_sequence(&binary, &["mise", "shims"]))
        && let Some(tool) = match_mise_tool(canonical, mise_tools)
    {
        if let Some(pinned) = tool
            .requested_version
            .as_deref()
            .filter(|v| !v.is_empty() && *v != "latest")
        {
            return Err(SkipReason::PinnedInMise {
                tool: tool.tool.clone(),
                version: pinned.to_owned(),
            });
        }
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::Mise {
                tool: tool.tool.clone(),
            },
        });
    }

    // 5. Built-in CLI self-updater.
    if let Some(args) = self_update_args(agent) {
        return Ok(UpdatePlan {
            agent,
            method: UpdateMethod::SelfUpdate {
                program: binary.clone(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            },
            binary,
        });
    }

    // 6. Kimi installed into `~/.local/bin` via `uv tool`.
    if agent == Agent::Kimi && has_uv {
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::UvTool {
                package: "kimi-cli".to_owned(),
            },
        });
    }

    Err(SkipReason::Unsupported)
}

/// Detects the update plan for `agent` on the local machine.
pub fn detect_update_plan_local(agent: Agent) -> std::result::Result<UpdatePlan, SkipReason> {
    let (path, home) = effective_search_path();
    let Some(binary) = find_agent_binary(agent, Some(path.as_os_str()), home.as_deref()) else {
        return Err(SkipReason::NotInstalled);
    };
    let canonical = std::fs::canonicalize(&binary).unwrap_or_else(|_| binary.clone());
    let mise_tools = if path_has_sequence(&canonical, &["mise", "installs"])
        || path_has_sequence(&binary, &["mise", "shims"])
    {
        query_mise_tools(Some(path.as_os_str()))
    } else {
        Vec::new()
    };
    let has_uv = find_program("uv", Some(path.as_os_str())).is_some();
    plan_for_paths(agent, binary, &canonical, &mise_tools, has_uv)
}

/// Updates one installed agent CLI on the local machine synchronously on the
/// calling worker thread, reporting progress labels via `on_step`.
pub fn update_agent_local(
    agent: Agent,
    on_step: impl Fn(String) + Send + Sync + 'static,
) -> Result<UpdateOutcome> {
    let (path, home) = effective_search_path();
    let Some(binary) = find_agent_binary(agent, Some(path.as_os_str()), home.as_deref()) else {
        return Ok(UpdateOutcome::Skipped {
            agent,
            reason: SkipReason::NotInstalled,
        });
    };
    let canonical = std::fs::canonicalize(&binary).unwrap_or_else(|_| binary.clone());
    let mise_tools = if path_has_sequence(&canonical, &["mise", "installs"])
        || path_has_sequence(&binary, &["mise", "shims"])
    {
        query_mise_tools(Some(path.as_os_str()))
    } else {
        Vec::new()
    };
    let has_uv = find_program("uv", Some(path.as_os_str())).is_some();
    let plan = match plan_for_paths(agent, binary, &canonical, &mise_tools, has_uv) {
        Ok(plan) => plan,
        Err(reason) => return Ok(UpdateOutcome::Skipped { agent, reason }),
    };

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
        Agent::Kimi => "uv tool upgrade kimi-cli".to_owned(),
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
echo "SHEPRD_STEP:Updating {display}…"
NPM_PKG="{npm_pkg}"
if [ "{agent_id}" != "claude" ] && [ -n "$NPM_PKG" ] && echo "$REAL" | grep -q "node_modules/"; then
  case "$REAL" in
    *"/.bun/"*) exec bun update -g "$NPM_PKG" ;;
    *"/pnpm/"*|*"/pnpm-global/"*) exec pnpm add -g "${{NPM_PKG}}@latest" ;;
    *"/.volta/"*) exec volta install "${{NPM_PKG}}@latest" ;;
    *"/lib/node_modules/"*)
      PREFIX="${{REAL%%/lib/node_modules/*}}"
      exec npm install --ignore-scripts -g --prefix "$PREFIX" "${{NPM_PKG}}@latest"
      ;;
    *) exec npm install --ignore-scripts -g "${{NPM_PKG}}@latest" ;;
  esac
fi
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
    exec uv tool upgrade "$PKG"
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
        self_cmd = self_cmd,
    ))
}

fn build_update_command(plan: &UpdatePlan, path: &OsStr) -> Command {
    let mut cmd = match &plan.method {
        UpdateMethod::SelfUpdate { program, args } => {
            let mut c = crate::new_command(program);
            c.args(args);
            c
        }
        UpdateMethod::Npm { package, prefix } => {
            let mut c = crate::new_command("npm");
            c.args(["install", "--ignore-scripts", "-g"]);
            if let Some(prefix) = prefix {
                c.arg("--prefix").arg(prefix);
            }
            c.arg(format!("{package}@latest"));
            c
        }
        UpdateMethod::Bun { package } => {
            let mut c = crate::new_command("bun");
            c.args(["update", "-g", package]);
            c
        }
        UpdateMethod::Pnpm { package } => {
            let mut c = crate::new_command("pnpm");
            c.args(["add", "-g", &format!("{package}@latest")]);
            c
        }
        UpdateMethod::Volta { package } => {
            let mut c = crate::new_command("volta");
            c.args(["install", &format!("{package}@latest")]);
            c
        }
        UpdateMethod::HomebrewFormula { formula } => {
            let mut c = crate::new_command("brew");
            c.args(["upgrade", formula]);
            c
        }
        UpdateMethod::HomebrewCask { cask } => {
            let mut c = crate::new_command("brew");
            c.args(["upgrade", "--cask", cask]);
            c
        }
        UpdateMethod::Mise { tool } => {
            let mut c = crate::new_command("mise");
            c.args(["upgrade", tool]);
            c
        }
        UpdateMethod::UvTool { package } => {
            let mut c = crate::new_command("uv");
            c.args(["tool", "upgrade", package]);
            c
        }
    };
    crate::login_env::apply(&mut cmd);
    cmd.env("PATH", path).env("NO_COLOR", "1").env("CI", "1");
    cmd
}

/// Extracts `(prefix, package_name)` when `path` passes through `node_modules`.
fn detect_node_modules(path: &Path) -> Option<(Option<PathBuf>, String)> {
    let components: Vec<Component<'_>> = path.components().collect();
    let idx = components
        .iter()
        .rposition(|comp| matches!(comp, Component::Normal(s) if *s == "node_modules"))?;
    let next = components.get(idx + 1)?;
    let Component::Normal(first) = next else {
        return None;
    };
    let first_str = first.to_str()?;
    let package = if first_str.starts_with('@') {
        let Component::Normal(second) = components.get(idx + 2)? else {
            return None;
        };
        format!("{first_str}/{}", second.to_str()?)
    } else {
        first_str.to_owned()
    };

    // Determine the npm `--prefix` directory: `<prefix>/lib/node_modules/...` on
    // Unix, or `<prefix>/node_modules/...` on Windows.
    let prefix_end = if idx >= 1
        && matches!(components.get(idx - 1), Some(Component::Normal(s)) if *s == "lib")
    {
        idx - 1
    } else {
        idx
    };
    let prefix = if prefix_end > 0 {
        let mut buf = PathBuf::new();
        for comp in &components[..prefix_end] {
            buf.push(comp.as_os_str());
        }
        (!buf.as_os_str().is_empty()).then_some(buf)
    } else {
        None
    };

    Some((prefix, package))
}

fn extract_component_after(path: &Path, marker: &str) -> Option<String> {
    let mut iter = path.components();
    while let Some(comp) = iter.next() {
        if let Component::Normal(name) = comp
            && name == marker
            && let Some(Component::Normal(value)) = iter.next()
        {
            let text = value.to_str()?;
            if !text.is_empty() {
                return Some(text.to_owned());
            }
        }
    }
    None
}

fn extract_uv_tool(path: &Path) -> Option<String> {
    let components: Vec<&OsStr> = path
        .components()
        .filter_map(|comp| match comp {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    for window in components.windows(3) {
        if window[0] == "uv" && window[1] == "tools" {
            let pkg = window[2].to_str()?;
            if !pkg.is_empty() {
                return Some(pkg.to_owned());
            }
        }
    }
    None
}

fn path_has_component(path: &Path, needle: &str) -> bool {
    path.components()
        .any(|comp| matches!(comp, Component::Normal(s) if s == needle))
}

fn path_has_sequence(path: &Path, sequence: &[&str]) -> bool {
    if sequence.is_empty() {
        return false;
    }
    let parts: Vec<&OsStr> = path
        .components()
        .filter_map(|comp| match comp {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    parts.windows(sequence.len()).any(|window| {
        window
            .iter()
            .zip(sequence.iter())
            .all(|(actual, expected)| *actual == OsStr::new(expected))
    })
}

fn match_mise_tool<'a>(canonical: &Path, tools: &'a [MiseTool]) -> Option<&'a MiseTool> {
    tools.iter().find(|entry| {
        !entry.install_path.as_os_str().is_empty() && canonical.starts_with(&entry.install_path)
    })
}

#[derive(Deserialize)]
struct RawMiseEntry {
    install_path: Option<String>,
    requested_version: Option<String>,
    #[serde(default)]
    installed: bool,
}

/// Parses `mise ls --current --json` into [`MiseTool`] entries.
pub fn parse_mise_ls_json(bytes: &[u8]) -> Vec<MiseTool> {
    let Ok(map) = serde_json::from_slice::<BTreeMap<String, Vec<RawMiseEntry>>>(bytes) else {
        return Vec::new();
    };
    let mut tools = Vec::new();
    for (tool, entries) in map {
        for entry in entries {
            if !entry.installed {
                continue;
            }
            let Some(install_path) = entry.install_path.filter(|p| !p.is_empty()) else {
                continue;
            };
            let canonical = std::fs::canonicalize(&install_path)
                .unwrap_or_else(|_| PathBuf::from(install_path));
            tools.push(MiseTool {
                tool: tool.clone(),
                install_path: canonical,
                requested_version: entry.requested_version,
            });
        }
    }
    tools
}

fn query_mise_tools(path: Option<&OsStr>) -> Vec<MiseTool> {
    let Some(mise) = find_program("mise", path) else {
        return Vec::new();
    };
    let mut cmd = crate::new_command(mise);
    cmd.args(["ls", "--current", "--json"]);
    crate::login_env::apply(&mut cmd);
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    cmd.env("NO_COLOR", "1");
    let Some(bytes) = run_capture_bounded(cmd, PROBE_TIMEOUT, MAX_MISE_JSON_BYTES) else {
        return Vec::new();
    };
    parse_mise_ls_json(&bytes)
}

fn normalize_version_output(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let trimmed: String = line.chars().take(MAX_VERSION_DISPLAY_CHARS).collect();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn run_capture_bounded(mut cmd: Command, timeout: Duration, max_bytes: usize) -> Option<Vec<u8>> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(max_bytes as u64).read_to_end(&mut buf);
        buf
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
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

    let status = match status {
        Some(status) if status.success() => status,
        _ => {
            drop(reader);
            return None;
        }
    };
    let _ = status;
    reader.join().ok()
}

fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(raw) = i32::try_from(child.id())
        && let Some(pid) = rustix::process::Pid::from_raw(raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
