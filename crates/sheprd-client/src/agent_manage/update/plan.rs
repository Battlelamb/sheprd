//! Binary discovery, install-method classification, Windows npm launcher
//! resolution, and `mise` pin detection for coding agent CLI updates.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

use serde::Deserialize;
use sheprd_chat_protocol::Agent;

use super::{
    MAX_VERSION_BYTES, PROBE_TIMEOUT, SkipReason, UpdateMethod, UpdatePlan, run_capture_bounded,
};
use crate::agent_manage::{find_program, search_path};

/// Cap for captured `mise ls --current --json` output.
const MAX_MISE_JSON_BYTES: usize = 512 * 1024;

/// Cap for reading small Windows npm `.cmd`/`.bat`/shell shim launchers.
const MAX_SHIM_BYTES: usize = 8 * 1024;

/// One tool entry parsed from `mise ls --current --json`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MiseTool {
    pub tool: String,
    pub install_path: PathBuf,
    pub requested_version: Option<String>,
}

/// Resolved path and metadata inputs for pure update-method planning.
#[derive(Clone, Debug)]
pub struct PlanInputs<'a> {
    /// Symlink-resolved path of the discovered binary.
    pub canonical: &'a Path,
    /// Underlying executable path resolved by `mise which`, when `mise` owns
    /// the shim.
    pub mise_which: Option<&'a Path>,
    /// Active `mise` tools from `mise ls --current --json`.
    pub mise_tools: &'a [MiseTool],
    /// `(prefix, package)` resolved from a Windows npm launcher/shim or sibling
    /// `node_modules` layout.
    pub launcher_npm: Option<(Option<PathBuf>, String)>,
    /// Whether `uv` is available on the search path.
    pub has_uv: bool,
}

impl Default for PlanInputs<'_> {
    fn default() -> Self {
        Self {
            canonical: Path::new(""),
            mise_which: None,
            mise_tools: &[],
            launcher_npm: None,
            has_uv: false,
        }
    }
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

/// Builds the local `PATH` used to discover and run CLI updaters, starting from
/// the user's login shell `PATH` (`crate::login_env::path()`) so desktop
/// launches find `nvm`, `fnm`, `mise`, Homebrew, and custom install directories.
///
/// May probe the login shell on Unix the first time: call only from a worker
/// thread, never the UI thread.
pub fn effective_search_path() -> (std::ffi::OsString, Option<PathBuf>) {
    let home = std::env::home_dir();
    let login_path = crate::login_env::path();
    let process_path = std::env::var_os("PATH");
    let merged = merge_search_paths(
        login_path.as_deref(),
        process_path.as_deref(),
        home.as_deref(),
    );
    (merged, home)
}

pub(super) fn merge_search_paths(
    login_path: Option<&OsStr>,
    process_path: Option<&OsStr>,
    home: Option<&Path>,
) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push_unique = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(path) = login_path {
        for dir in std::env::split_paths(path) {
            push_unique(dir);
        }
    }
    if let Some(path) = process_path {
        for dir in std::env::split_paths(path) {
            push_unique(dir);
        }
    }
    for dir in std::env::split_paths(&search_path(None, home)) {
        push_unique(dir);
    }
    #[cfg(windows)]
    for dir in antigravity_preferred_dirs(home) {
        push_unique(dir);
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Returns every built-in agent whose CLI binary is currently installed on this
/// host, in [`Agent::ALL`] order. Call from a worker thread.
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

/// Whether `binary` or `canonical` indicates ownership by `mise` (either a shim
/// in `mise/shims/`, an executable inside `mise/installs/`, or a symlink to the
/// `mise` binary itself).
fn is_mise_owned(binary: &Path, canonical: &Path) -> bool {
    path_has_sequence(binary, &["mise", "shims"])
        || path_has_sequence(canonical, &["mise", "installs"])
        || canonical
            .file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case("mise"))
}

/// Determines the update plan for `agent` from resolved paths and probe inputs.
pub fn plan_for_paths(
    agent: Agent,
    binary: PathBuf,
    inputs: &PlanInputs<'_>,
) -> Result<UpdatePlan, SkipReason> {
    let resolved = inputs.mise_which.unwrap_or(inputs.canonical);

    // 1. Node package managers (checked before `mise` because npm globals
    //    installed under mise's Node live inside `mise/installs/node/.../node_modules/`).
    let npm_match = detect_node_modules(resolved)
        .filter(|(_, pkg)| npm_package(agent).is_some_and(|expected| expected == pkg))
        .or_else(|| {
            inputs
                .launcher_npm
                .clone()
                .filter(|(_, pkg)| npm_package(agent).is_some_and(|expected| expected == pkg))
        });

    if let Some((prefix, package)) = npm_match {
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
        let check_path = prefix.as_deref().unwrap_or(resolved);
        let method = if path_has_sequence(resolved, &[".bun", "install", "global"])
            || path_has_component(resolved, ".bun")
            || path_has_component(check_path, ".bun")
        {
            UpdateMethod::Bun { package }
        } else if path_has_component(resolved, "pnpm")
            || path_has_component(resolved, "pnpm-global")
            || path_has_component(check_path, "pnpm")
            || path_has_component(check_path, "pnpm-global")
        {
            UpdateMethod::Pnpm { package }
        } else if path_has_component(resolved, ".volta") || path_has_component(check_path, ".volta")
        {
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
    if let Some(formula) = extract_component_after(resolved, "Cellar") {
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::HomebrewFormula { formula },
        });
    }
    if let Some(cask) = extract_component_after(resolved, "Caskroom") {
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::HomebrewCask { cask },
        });
    }

    // 3. `uv tool` installs (e.g. Kimi CLI).
    if let Some(package) = extract_uv_tool(resolved) {
        return Ok(UpdatePlan {
            agent,
            binary,
            method: UpdateMethod::UvTool { package },
        });
    }

    // 4. `mise`-managed standalone tools (respecting explicit version pins, and
    //    never falling through to a self-updater if mise ownership is unresolved).
    if is_mise_owned(&binary, inputs.canonical) || is_mise_owned(&binary, resolved) {
        let Some(tool) = match_mise_tool(resolved, inputs.mise_tools) else {
            return Err(SkipReason::UnresolvedMise);
        };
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
    if agent == Agent::Kimi && inputs.has_uv {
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

/// Resolves Windows (or shim-based) npm launchers whose canonical path sits
/// outside `node_modules/` (such as `%APPDATA%\npm\gemini.cmd`).
pub fn resolve_npm_launcher(binary: &Path, agent: Agent) -> Option<(Option<PathBuf>, String)> {
    let expected = npm_package(agent)?;
    let parent = binary.parent()?;

    // 1. Inspect small shim scripts (`.cmd`, `.bat`, or extensionless npm shims)
    //    for a `node_modules/<expected>` reference.
    if let Ok(meta) = std::fs::metadata(binary)
        && meta.is_file()
        && meta.len() <= MAX_SHIM_BYTES as u64
        && let Ok(bytes) = std::fs::read(binary)
        && let Ok(text) = std::str::from_utf8(&bytes)
        && let Some(pkg) = extract_npm_package_from_shim(text, expected)
    {
        let prefix = npm_prefix_from_launcher_dir(parent);
        return Some((Some(prefix), pkg));
    }

    // 2. Check sibling `node_modules/<expected>/package.json` (Windows npm
    //    global prefix) or `../lib/node_modules/<expected>/package.json`.
    let rel_pkg = PathBuf::from(expected);
    if parent
        .join("node_modules")
        .join(&rel_pkg)
        .join("package.json")
        .is_file()
    {
        return Some((Some(parent.to_path_buf()), expected.to_owned()));
    }
    if parent
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        && let Some(prefix) = parent.parent()
        && prefix
            .join("lib")
            .join("node_modules")
            .join(&rel_pkg)
            .join("package.json")
            .is_file()
    {
        return Some((Some(prefix.to_path_buf()), expected.to_owned()));
    }
    None
}

fn extract_npm_package_from_shim(text: &str, expected: &str) -> Option<String> {
    let normalized = text.replace('\\', "/");
    let needle = format!("node_modules/{expected}/");
    if normalized.contains(&needle) {
        return Some(expected.to_owned());
    }
    None
}

fn npm_prefix_from_launcher_dir(dir: &Path) -> PathBuf {
    if dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        && let Some(parent) = dir.parent()
        && !parent.as_os_str().is_empty()
    {
        return parent.to_path_buf();
    }
    dir.to_path_buf()
}

/// Detects the update plan for `agent` on the local machine. Call from a worker
/// thread.
pub fn detect_update_plan_local(agent: Agent) -> Result<UpdatePlan, SkipReason> {
    let (path, home) = effective_search_path();
    detect_update_plan_with_path(agent, path.as_os_str(), home.as_deref())
}

pub(super) fn detect_update_plan_with_path(
    agent: Agent,
    path: &OsStr,
    home: Option<&Path>,
) -> Result<UpdatePlan, SkipReason> {
    let Some(binary) = find_agent_binary(agent, Some(path), home) else {
        return Err(SkipReason::NotInstalled);
    };
    let canonical = std::fs::canonicalize(&binary).unwrap_or_else(|_| binary.clone());
    let mise_owned = is_mise_owned(&binary, &canonical);
    let mise_which = if mise_owned {
        query_mise_which(binary_name(agent), Some(path))
    } else {
        None
    };
    let mise_tools = if mise_owned {
        query_mise_tools(Some(path))
    } else {
        Vec::new()
    };
    let launcher_npm = resolve_npm_launcher(mise_which.as_deref().unwrap_or(&binary), agent);
    let has_uv = find_program("uv", Some(path)).is_some();
    let inputs = PlanInputs {
        canonical: &canonical,
        mise_which: mise_which.as_deref(),
        mise_tools: &mise_tools,
        launcher_npm,
        has_uv,
    };
    plan_for_paths(agent, binary, &inputs)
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

fn query_mise_which(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let mise = find_program("mise", path)?;
    let mut cmd = crate::new_command(mise);
    cmd.args(["which", program]);
    crate::login_env::apply(&mut cmd);
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    cmd.env("NO_COLOR", "1");
    let bytes = run_capture_bounded(cmd, PROBE_TIMEOUT, MAX_VERSION_BYTES)?;
    let line = String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
        .to_owned();
    let resolved = PathBuf::from(line);
    Some(std::fs::canonicalize(&resolved).unwrap_or(resolved))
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
