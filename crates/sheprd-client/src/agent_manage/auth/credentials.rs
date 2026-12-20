//! Passive credential detection, private API-key storage, and terminal output
//! parsing (ANSI stripping, allowlisted OAuth URL extraction, and device codes)
//! for built-in ACP coding agents.

use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Stdio;
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use sheprd_chat_protocol::{Agent, MAX_AUTH_CODE_BYTES};

use super::super::{Error, Result};

/// Called on the saving worker after a successful private file replacement.
/// Arguments are the agent name, provider variable and borrowed secret. The
/// host can install `sheprd_credentials::vault::auto_capture::capture_agent_api_key`
/// without coupling the headless client to a platform credential store.
pub type ApiKeyCapture = Arc<dyn Fn(&str, &str, &str) + Send + Sync>;

static API_KEY_CAPTURE: RwLock<Option<ApiKeyCapture>> = RwLock::new(None);

/// Replace the process-wide save hook, or pass `None` to unregister it.
pub fn register_api_key_capture(hook: Option<ApiKeyCapture>) {
    *API_KEY_CAPTURE
        .write()
        .unwrap_or_else(PoisonError::into_inner) = hook;
}

/// Primary environment variable name for an agent's API key.
pub fn api_key_env_var(agent: Agent, value: &str) -> &'static str {
    let trimmed = value.trim();
    match agent {
        Agent::Claude => "ANTHROPIC_API_KEY",
        Agent::Codex => "OPENAI_API_KEY",
        Agent::Gemini => "GEMINI_API_KEY",
        Agent::Copilot => "GITHUB_TOKEN",
        Agent::Kimi => "KIMI_API_KEY",
        Agent::Muse => "MUSE_API_KEY",
        Agent::Opencode | Agent::Pi => {
            if trimmed.starts_with("sk-ant-") {
                "ANTHROPIC_API_KEY"
            } else if trimmed.starts_with("AIza") {
                "GEMINI_API_KEY"
            } else if trimmed.starts_with("sk-") {
                "OPENAI_API_KEY"
            } else {
                "ANTHROPIC_API_KEY"
            }
        }
        Agent::Antigravity => "GEMINI_API_KEY",
    }
}

fn env_file_in(config_dir: &Path, agent: Agent) -> PathBuf {
    config_dir
        .join("agent-env")
        .join(format!("{}.env", agent.name()))
}

/// Loads keys from Sheprd's config directory, falling back to the legacy file
/// only until this agent has its own file there.
pub fn saved_env(agent: Agent) -> Vec<(String, String)> {
    saved_env_in(
        agent,
        std::env::home_dir().as_deref(),
        crate::local_path::config_dir().ok().as_deref(),
    )
}

pub(crate) fn saved_env_in(
    agent: Agent,
    home: Option<&Path>,
    config_dir: Option<&Path>,
) -> Vec<(String, String)> {
    if let Some(dir) = config_dir {
        match std::fs::read_to_string(env_file_in(dir, agent)) {
            Ok(text) => return parse_env(&text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Vec::new(),
        }
    }
    home.map(|home| load_env_file(&env_file_in(&home.join(".herdr"), agent)))
        .unwrap_or_default()
}

pub fn load_env_file(path: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(path)
        .map(|text| parse_env(&text))
        .unwrap_or_default()
}

fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            let k = k.trim();
            let v = v.trim();
            if k.is_empty() || v.is_empty() {
                return None;
            }
            Some((k.to_owned(), v.to_owned()))
        })
        .collect()
}

/// Persists an API key in Sheprd's `agent-env/<agent>.env` (mode 0600 on Unix).
pub fn save_api_key(agent: Agent, value: &str) -> Result<String> {
    let cleaned = value.trim();
    if cleaned.is_empty() || cleaned.len() > MAX_AUTH_CODE_BYTES || cleaned.contains(['\n', '\r']) {
        return Err(Error::InvalidApiKey);
    }
    save_api_key_to(
        &crate::local_path::config_dir()?,
        std::env::home_dir().as_deref(),
        agent,
        cleaned,
    )
}

pub(crate) fn save_api_key_to(
    config_dir: &Path,
    home: Option<&Path>,
    agent: Agent,
    cleaned: &str,
) -> Result<String> {
    let dir = config_dir.join("agent-env");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(Error::CreateEnvDir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(Error::CreateEnvDir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dir).map_err(Error::CreateEnvDir)?;

    let key_name = api_key_env_var(agent, cleaned);
    // OpenCode and Pi can have keys for several providers in the legacy file.
    let mut existing = saved_env_in(agent, home, Some(config_dir));
    existing.retain(|(k, _)| k != key_name);
    existing.push((key_name.to_owned(), cleaned.to_owned()));
    let body = existing
        .iter()
        .map(|(k, v)| format!("{k}={v}\n"))
        .collect::<String>();
    write_private_file(&dir, &env_file_in(config_dir, agent), body.as_bytes())
        .map_err(Error::WriteEnvFile)?;
    let hook = API_KEY_CAPTURE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(capture) = hook {
        capture(agent.name(), key_name, cleaned);
    }
    Ok(key_name.to_owned())
}

#[cfg(unix)]
fn write_private_file(dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let pid = std::process::id();
    let (tmp_path, mut file) = loop {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!(".tmp.{pid}.{seq}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(f) => break (candidate, f),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };
    let result = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    result
}

#[cfg(not(unix))]
fn write_private_file(_dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Passive, non-interactive check for whether `agent` appears to hold
/// credentials on this host (saved keys, process environment variables, or
/// the agent's standard credential files).
pub fn is_authenticated(agent: Agent) -> bool {
    let authenticated = is_authenticated_in(
        agent,
        std::env::home_dir().as_deref(),
        crate::local_path::config_dir().ok().as_deref(),
        |name| std::env::var(name).ok(),
    );
    #[cfg(target_os = "macos")]
    let authenticated =
        authenticated || (agent == Agent::Claude && has_macos_claude_keychain_item());
    authenticated
}

/// Checks credentials with explicit home and Sheprd config directories.
pub fn is_authenticated_in(
    agent: Agent,
    home: Option<&Path>,
    config_dir: Option<&Path>,
    env_lookup: impl Fn(&str) -> Option<String>,
) -> bool {
    let has_env = |keys: &[&str]| {
        keys.iter()
            .any(|k| env_lookup(k).is_some_and(|v| !v.trim().is_empty()))
    };
    if !saved_env_in(agent, home, config_dir).is_empty() {
        return true;
    }
    let non_empty_file = |path: PathBuf| {
        std::fs::metadata(path)
            .map(|m| m.is_file() && m.len() > 0)
            .unwrap_or(false)
    };
    match agent {
        Agent::Claude => {
            if has_env(&["ANTHROPIC_API_KEY"]) {
                return true;
            }
            let Some(home) = home else { return false };
            non_empty_file(home.join(".claude").join(".credentials.json"))
                || non_empty_file(home.join(".claude").join("credentials.json"))
                || std::fs::read_to_string(home.join(".claude.json"))
                    .map(|text| text.contains("\"oauthAccount\""))
                    .unwrap_or(false)
        }
        Agent::Codex => {
            if has_env(&["OPENAI_API_KEY"]) {
                return true;
            }
            let codex_home = env_lookup("CODEX_HOME")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
                .or_else(|| home.map(|h| h.join(".codex")));
            codex_home.is_some_and(|dir| non_empty_file(dir.join("auth.json")))
        }
        Agent::Copilot => {
            if has_env(&["GITHUB_TOKEN", "GH_TOKEN", "COPILOT_GITHUB_TOKEN"]) {
                return true;
            }
            let Some(home) = home else { return false };
            let xdg_cfg = env_lookup("XDG_CONFIG_HOME")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"));
            non_empty_file(xdg_cfg.join("gh").join("hosts.yml"))
                || non_empty_file(xdg_cfg.join("github-copilot").join("hosts.json"))
                || non_empty_file(xdg_cfg.join("github-copilot").join("apps.json"))
                || non_empty_file(home.join(".copilot").join("config.json"))
        }
        Agent::Gemini => {
            if has_env(&["GEMINI_API_KEY", "GOOGLE_API_KEY"]) {
                return true;
            }
            let Some(home) = home else { return false };
            non_empty_file(home.join(".gemini").join("oauth_creds.json"))
        }
        Agent::Kimi => {
            if has_env(&["KIMI_API_KEY", "MOONSHOT_API_KEY"]) {
                return true;
            }
            let Some(home) = home else { return false };
            let kimi_code_home = env_lookup("KIMI_CODE_HOME")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".kimi-code"));
            non_empty_file(kimi_code_home.join("credentials").join("kimi-code.json"))
                || non_empty_file(home.join(".kimi").join("credentials.json"))
                || non_empty_file(home.join(".kimi").join("config.toml"))
        }
        Agent::Opencode => {
            if has_env(&["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY"]) {
                return true;
            }
            let Some(home) = home else { return false };
            let xdg_data = env_lookup("XDG_DATA_HOME")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local").join("share"));
            non_empty_file(xdg_data.join("opencode").join("auth.json"))
        }
        Agent::Pi => {
            if has_env(&["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY"]) {
                return true;
            }
            let Some(home) = home else { return false };
            non_empty_file(home.join(".pi").join("agent").join("auth.json"))
        }
        Agent::Antigravity => {
            if has_env(&["GEMINI_API_KEY"]) {
                return true;
            }
            let Some(home) = home else { return false };
            non_empty_file(
                home.join(".gemini")
                    .join("antigravity")
                    .join("credentials.json"),
            ) || non_empty_file(home.join(".gemini").join("oauth_creds.json"))
        }
        Agent::Muse => {
            if has_env(&["MUSE_API_KEY"]) {
                return true;
            }
            let Some(home) = home else { return false };
            non_empty_file(home.join(".muse").join("credentials.json"))
        }
    }
}

#[cfg(target_os = "macos")]
fn has_macos_claude_keychain_item() -> bool {
    crate::new_command("/usr/bin/security")
        .args(["find-generic-password", "-s", "Claude Code-credentials"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Strips ANSI CSI/OSC escape sequences from terminal output lines.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' || (next == '\x1b' && chars.peek() == Some(&'\\')) {
                            if next == '\x1b' {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c);
        }
    }
    out
}

/// Official OAuth/device-auth domain allowlist for each built-in coding agent.
/// Terminal output is untrusted; URLs outside these domains are never surfaced
/// as tappable sign-in links on mobile clients.
fn allowed_auth_domains(agent: Agent) -> &'static [&'static str] {
    match agent {
        Agent::Claude => &["claude.ai", "anthropic.com"],
        Agent::Codex => &["openai.com", "chatgpt.com"],
        Agent::Copilot => &["github.com"],
        Agent::Gemini | Agent::Antigravity => &["accounts.google.com", "google.com"],
        Agent::Kimi => &["kimi.com", "moonshot.cn", "moonshot.ai"],
        Agent::Muse => &["muse.ai"],
        Agent::Opencode | Agent::Pi => &[
            "opencode.ai",
            "claude.ai",
            "anthropic.com",
            "openai.com",
            "chatgpt.com",
            "github.com",
            "accounts.google.com",
        ],
    }
}

/// Returns true iff `candidate` is an HTTPS URL without userinfo or custom port
/// whose hostname is an exact or subdomain match of `agent`'s allowed auth domains.
pub fn is_allowed_auth_url(agent: Agent, candidate: &str) -> bool {
    let Some(rest) = candidate.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((h, "443")) => h,
        Some(_) => return false,
        None => authority,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    allowed_auth_domains(agent).iter().any(|allowed| {
        host == *allowed
            || (host.len() > allowed.len()
                && host.ends_with(allowed)
                && host.as_bytes()[host.len() - allowed.len() - 1] == b'.')
    })
}

/// Extracts the first `https://` URL on `line` whose host belongs to `agent`'s
/// official sign-in domain allowlist.
pub fn extract_url_for_agent(agent: Agent, line: &str) -> Option<String> {
    let mut rest = line;
    while let Some(start) = rest.find("https://") {
        let tail = &rest[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
            .unwrap_or(tail.len());
        let candidate = tail[..end].trim_end_matches(['.', ',', ';']);
        if is_allowed_auth_url(agent, candidate) {
            return Some(candidate.to_owned());
        }
        rest = &tail[end.max("https://".len())..];
    }
    None
}

/// Extracts a device authorization user code like `ABCD-1234` or `WDJB-MJHT`.
pub fn extract_device_code(line: &str) -> Option<String> {
    for raw in line.split_whitespace() {
        let token = raw.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        if let Some((left, right)) = token.split_once('-')
            && !right.contains('-')
            && (4..=5).contains(&left.len())
            && (4..=5).contains(&right.len())
            && left
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && right
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && (left.chars().any(|c| c.is_ascii_uppercase())
                || right.chars().any(|c| c.is_ascii_uppercase()))
        {
            return Some(token.to_owned());
        }
    }
    None
}
