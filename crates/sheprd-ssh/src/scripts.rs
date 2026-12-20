//! POSIX shell script builders for read-only preflight, idempotent `herdr-core`,
//! `sheprd-remote-control`, and `sheprd-acp` installation, optional coding
//! agents, user-service startup, and zero-touch `enroll` / `relay-enroll` on
//! Linux and macOS SSH hosts.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Pinned `herdr-core` release shared with the desktop app (`scripts/release/herdr-core.json`).
const PINNED_CORE: &str = include_str!("../../../scripts/release/herdr-core.json");

#[derive(Debug, Deserialize)]
struct PinnedCore {
    targets: BTreeMap<String, PinnedBuild>,
}

#[derive(Debug, Deserialize)]
struct PinnedBuild {
    url: String,
    sha256: String,
}

/// Remote operating system detected during preflight.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteOs {
    Linux,
    Macos,
}

/// Remote CPU architecture detected during preflight.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteArch {
    X86_64,
    Aarch64,
}

impl RemoteOs {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
        }
    }
}

impl RemoteArch {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }

    #[must_use]
    pub const fn linux_musl_target(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64-unknown-linux-musl",
            Self::Aarch64 => "aarch64-unknown-linux-musl",
        }
    }

    #[must_use]
    pub const fn node_arch(self) -> &'static str {
        match self {
            Self::X86_64 => "x64",
            Self::Aarch64 => "arm64",
        }
    }
}

/// Optional coding agents to install on the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodingAgent {
    Claude,
    Codex,
    Copilot,
    Gemini,
    Opencode,
    Pi,
    Kimi,
}

/// Relay entry written to `[remote]` `relays` when remote relay access is enabled.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelayConfigEntry {
    pub endpoint: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub pin: Option<String>,
}

/// Result of the read-only preflight probe on the remote host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PreflightInfo {
    pub os: RemoteOs,
    pub arch: RemoteArch,
    pub os_pretty: String,
    pub hostname: String,
    pub user: String,
    pub home: String,
    pub has_curl: bool,
    pub has_checksum: bool,
    pub has_systemd_user: bool,
    pub has_launchctl: bool,
    pub has_core: bool,
    pub has_daemon: bool,
    pub has_app: bool,
    pub existing_agents: Vec<String>,
}

/// Quotes a string safely for POSIX `/bin/sh`.
#[must_use]
pub fn shell_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Read-only POSIX preflight probe that prints key=value lines (no python/jq required).
#[must_use]
pub fn preflight_script() -> &'static str {
    r#"set -u
export PATH="$HOME/.local/bin:$HOME/.opencode/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
os=$(uname -s 2>/dev/null || echo unknown)
arch=$(uname -m 2>/dev/null || echo unknown)
host=$(hostname -s 2>/dev/null || hostname 2>/dev/null || echo host)
user=$(id -un 2>/dev/null || echo "${USER:-user}")
pretty=""
if [ "$os" = "Darwin" ]; then
  ver=$(sw_vers -productVersion 2>/dev/null || true)
  pretty="macOS${ver:+ $ver}"
elif [ -r /etc/os-release ]; then
  pretty=$(sed -n 's/^PRETTY_NAME=//p' /etc/os-release | head -n 1 | tr -d '"')
fi
[ -n "$pretty" ] || pretty="$os"

has_curl=0; command -v curl >/dev/null 2>&1 && has_curl=1
has_checksum=0
if command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1; then has_checksum=1; fi

has_systemd_user=0
if [ "$os" = "Linux" ] && command -v systemctl >/dev/null 2>&1; then
  uid=$(id -u)
  if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -d "/run/user/$uid" ]; then
    export XDG_RUNTIME_DIR="/run/user/$uid"
  fi
  if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && [ -S "/run/user/$uid/bus" ]; then
    export DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus"
  fi
  if systemctl --user show-environment >/dev/null 2>&1; then
    has_systemd_user=1
  fi
fi

has_launchctl=0
if [ "$os" = "Darwin" ] && command -v launchctl >/dev/null 2>&1; then has_launchctl=1; fi

has_core=0
for p in "$HOME/.local/bin/herdr-core" /usr/local/bin/herdr-core /opt/homebrew/bin/herdr-core /Applications/Sheprd.app/Contents/MacOS/herdr-core "$HOME/Applications/Sheprd.app/Contents/MacOS/herdr-core"; do
  if [ -x "$p" ]; then has_core=1; break; fi
done
if [ "$has_core" = 0 ] && command -v herdr-core >/dev/null 2>&1; then has_core=1; fi

has_app=0
for app in /Applications/Sheprd.app "$HOME/Applications/Sheprd.app"; do
  if [ -x "$app/Contents/MacOS/sheprd-remote-control" ]; then has_app=1; break; fi
done

has_daemon=0
for p in "$HOME/.local/bin/sheprd-remote-control" "$HOME/.local/bin/herdr-remote-control" /usr/local/bin/sheprd-remote-control /Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control "$HOME/Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control"; do
  if [ -x "$p" ]; then has_daemon=1; break; fi
done
if [ "$has_daemon" = 0 ] && (command -v sheprd-remote-control >/dev/null 2>&1 || command -v herdr-remote-control >/dev/null 2>&1); then has_daemon=1; fi

agents=""
for a in claude codex copilot gemini opencode pi kimi; do
  if command -v "$a" >/dev/null 2>&1; then
    agents="${agents}${agents:+,}${a}"
  fi
done

printf 'OS=%s\nARCH=%s\nPRETTY=%s\nHOST=%s\nUSER=%s\nHOME=%s\nCURL=%s\nCHECKSUM=%s\nSYSTEMD=%s\nLAUNCHCTL=%s\nCORE=%s\nDAEMON=%s\nAPP=%s\nAGENTS=%s\n' \
  "$os" "$arch" "$pretty" "$host" "$user" "$HOME" "$has_curl" "$has_checksum" "$has_systemd_user" "$has_launchctl" "$has_core" "$has_daemon" "$has_app" "$agents"
"#
}

/// Parses output from [`preflight_script`].
pub fn parse_preflight(output: &str) -> Result<PreflightInfo> {
    let mut map = BTreeMap::new();
    for line in output.lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim(), v.trim());
        }
    }
    let raw_os = map.get("OS").copied().unwrap_or("");
    let raw_arch = map.get("ARCH").copied().unwrap_or("");
    let os = match raw_os {
        "Linux" => RemoteOs::Linux,
        "Darwin" => RemoteOs::Macos,
        other => {
            return Err(Error::UnsupportedPlatform(format!(
                "{other} {raw_arch} (only Linux and macOS are supported)"
            )));
        }
    };
    let arch = match raw_arch {
        "x86_64" | "amd64" => RemoteArch::X86_64,
        "aarch64" | "arm64" => RemoteArch::Aarch64,
        other => {
            return Err(Error::UnsupportedPlatform(format!(
                "{raw_os} {other} (only x86_64 and arm64 are supported)"
            )));
        }
    };
    let flag = |key: &str| map.get(key).copied() == Some("1");
    let get = |key: &str, fallback: &str| {
        map.get(key)
            .copied()
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback)
            .to_owned()
    };
    let existing_agents = map
        .get("AGENTS")
        .copied()
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    Ok(PreflightInfo {
        os,
        arch,
        os_pretty: get("PRETTY", os.as_str()),
        hostname: get("HOST", "host"),
        user: get("USER", "user"),
        home: get("HOME", ""),
        has_curl: flag("CURL"),
        has_checksum: flag("CHECKSUM"),
        has_systemd_user: flag("SYSTEMD"),
        has_launchctl: flag("LAUNCHCTL"),
        has_core: flag("CORE"),
        has_daemon: flag("DAEMON"),
        has_app: flag("APP"),
        existing_agents,
    })
}

/// Idempotent `herdr-core` installer matching `crates/sheprd-remote/src/core_install.rs`.
/// Never overwrites an existing working `herdr-core`.
pub fn install_core_script(os: RemoteOs, arch: RemoteArch) -> Result<String> {
    let pinned: PinnedCore = serde_json::from_str(PINNED_CORE)
        .map_err(|e| Error::Internal(format!("invalid pinned herdr-core manifest: {e}")))?;
    let key = format!("{}-{}", os.as_str(), arch.as_str());
    let build = pinned
        .targets
        .get(&key)
        .ok_or_else(|| Error::UnsupportedPlatform(format!("no pinned herdr-core for {key}")))?;
    let url = shell_quote(&build.url);
    let sha = shell_quote(&build.sha256);

    Ok(format!(
        r#"set -eu
export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
for p in "$HOME/.local/bin/herdr-core" /usr/local/bin/herdr-core /opt/homebrew/bin/herdr-core /Applications/Sheprd.app/Contents/MacOS/herdr-core "$HOME/Applications/Sheprd.app/Contents/MacOS/herdr-core"; do
  if [ -x "$p" ]; then
    echo "herdr-core already installed at $p"
    exit 0
  fi
done
if command -v herdr-core >/dev/null 2>&1; then
  echo "herdr-core already on PATH"
  exit 0
fi
if command -v sha256sum >/dev/null 2>&1; then check() {{ sha256sum "$1" | cut -d' ' -f1; }}
elif command -v shasum >/dev/null 2>&1; then check() {{ shasum -a 256 "$1" | cut -d' ' -f1; }}
else echo "sha256sum or shasum is required" >&2; exit 6; fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "Downloading herdr-core..."
curl -fsSL --connect-timeout 30 --speed-limit 1024 --speed-time 60 --max-time 300 {url} -o "$work/core.tar.gz"
got=$(check "$work/core.tar.gz")
if [ "$got" != {sha} ]; then
  echo "herdr-core SHA-256 mismatch (got $got)" >&2
  exit 7
fi
tar -xzf "$work/core.tar.gz" -C "$work" herdr-core
mkdir -p "$HOME/.local/bin"
chmod 755 "$work/herdr-core"
mv -f "$work/herdr-core" "$HOME/.local/bin/herdr-core.new.$$"
mv -f "$HOME/.local/bin/herdr-core.new.$$" "$HOME/.local/bin/herdr-core"
[ -e "$HOME/.local/bin/hc" ] || [ -L "$HOME/.local/bin/hc" ] || ln -s herdr-core "$HOME/.local/bin/hc" 2>/dev/null || true
echo "Installed herdr-core to $HOME/.local/bin/herdr-core"
"#
    ))
}

pub use crate::agents::install_agents_script;
use crate::manifest::VerifiedAsset;

/// Fetches a release manifest and its detached 64-byte Ed25519 signature over HTTPS
/// and prints `MANIFEST_B64=...` and `SIG_B64=...` for cryptographic verification on the phone.
#[must_use]
pub fn fetch_release_manifest_script(manifest_name: &str, sig_name: &str) -> String {
    format!(
        r#"set -eu
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
base="https://github.com/sheprd-labs/sheprd/releases/latest/download"
curl -fsSL --connect-timeout 30 --max-time 60 "$base/{manifest_name}" -o "$work/m.json"
curl -fsSL --connect-timeout 30 --max-time 60 "$base/{sig_name}" -o "$work/m.sig"
printf 'MANIFEST_B64=%s\n' "$(base64 < "$work/m.json" | tr -d '\r\n')"
printf 'SIG_B64=%s\n' "$(base64 < "$work/m.sig" | tr -d '\r\n')"
"#
    )
}

/// Links an already-installed `Sheprd.app` on macOS into `~/.local/bin`.
#[must_use]
pub fn link_existing_macos_app_script() -> String {
    r#"set -eu
for app in /Applications/Sheprd.app "$HOME/Applications/Sheprd.app"; do
  if [ -x "$app/Contents/MacOS/sheprd-remote-control" ]; then
    mkdir -p "$HOME/.local/bin"
    ln -sfn "$app/Contents/MacOS/sheprd-remote-control" "$HOME/.local/bin/sheprd-remote-control"
    ln -sfn "$app/Contents/MacOS/sheprd-remote-control" "$HOME/.local/bin/herdr-remote-control"
    if [ -x "$app/Contents/MacOS/sheprd-acp" ]; then
      ln -sfn "$app/Contents/MacOS/sheprd-acp" "$HOME/.local/bin/sheprd-acp"
    fi
    echo "Using existing $app"
    exit 0
  fi
done
echo "Sheprd.app not found" >&2
exit 1
"#
    .to_owned()
}

/// Downloads and installs the Ed25519-manifest-verified macOS `Sheprd.app` archive.
#[must_use]
pub fn install_verified_sheprd_macos_script(asset: &VerifiedAsset) -> String {
    let ver = &asset.version;
    let name = &asset.name;
    let sha = &asset.sha256;
    format!(
        r#"set -eu
export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
for app in /Applications/Sheprd.app "$HOME/Applications/Sheprd.app"; do
  if [ -x "$app/Contents/MacOS/sheprd-remote-control" ]; then
    mkdir -p "$HOME/.local/bin"
    ln -sfn "$app/Contents/MacOS/sheprd-remote-control" "$HOME/.local/bin/sheprd-remote-control"
    ln -sfn "$app/Contents/MacOS/sheprd-remote-control" "$HOME/.local/bin/herdr-remote-control"
    [ -x "$app/Contents/MacOS/sheprd-acp" ] && ln -sfn "$app/Contents/MacOS/sheprd-acp" "$HOME/.local/bin/sheprd-acp"
    echo "Using existing $app"
    exit 0
  fi
done

base="https://github.com/sheprd-labs/sheprd/releases/download/v{ver}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "Downloading verified Sheprd {ver} for macOS..."
curl -fsSL --connect-timeout 30 --max-time 600 "$base/{name}" -o "$work/{name}"
got=$(shasum -a 256 "$work/{name}" | cut -d' ' -f1)
if [ "$got" != "{sha}" ]; then
  echo "Verified SHA-256 mismatch for {name}" >&2
  exit 7
fi
mkdir -p "$work/unpack" "$HOME/Applications" "$HOME/.local/bin"
tar -xzf "$work/{name}" -C "$work/unpack"
app_src=$(find "$work/unpack" -maxdepth 2 -name "Sheprd.app" -type d | head -n 1)
if [ -z "$app_src" ]; then
  echo "Sheprd.app not found in archive" >&2
  exit 1
fi
codesign --verify --deep --strict "$app_src"
rm -rf "$HOME/Applications/Sheprd.app.new"
mv "$app_src" "$HOME/Applications/Sheprd.app.new"
rm -rf "$HOME/Applications/Sheprd.app"
mv "$HOME/Applications/Sheprd.app.new" "$HOME/Applications/Sheprd.app"
app="$HOME/Applications/Sheprd.app"
ln -sfn "$app/Contents/MacOS/sheprd-remote-control" "$HOME/.local/bin/sheprd-remote-control"
ln -sfn "$app/Contents/MacOS/sheprd-remote-control" "$HOME/.local/bin/herdr-remote-control"
[ -x "$app/Contents/MacOS/sheprd-acp" ] && ln -sfn "$app/Contents/MacOS/sheprd-acp" "$HOME/.local/bin/sheprd-acp"
echo "Installed verified Sheprd {ver} to $app"
"#
    )
}

/// Downloads and installs the Ed25519-manifest-verified Linux `sheprd-remote-control` binary.
#[must_use]
pub fn install_verified_sheprd_linux_daemon_script(asset: &VerifiedAsset) -> String {
    let ver = &asset.version;
    let name = &asset.name;
    let sha = &asset.sha256;
    format!(
        r#"set -eu
export PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
if command -v sha256sum >/dev/null 2>&1; then check_file() {{ sha256sum "$1" | cut -d' ' -f1; }}
elif command -v shasum >/dev/null 2>&1; then check_file() {{ shasum -a 256 "$1" | cut -d' ' -f1; }}
else echo "sha256sum or shasum is required" >&2; exit 6; fi

dir="$HOME/.local/share/herdr-remote-control/bin/{ver}"
if [ -x "$dir/herdr-remote-control" ] && [ "$(check_file "$dir/herdr-remote-control")" = "{sha}" ]; then
  mkdir -p "$HOME/.local/bin"
  ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/herdr-remote-control"
  ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/sheprd-remote-control"
  echo "Sheprd daemon {ver} already verified"
  exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "Downloading verified sheprd-remote-control {ver}..."
curl -fsSL --connect-timeout 30 --max-time 300 \
  "https://github.com/sheprd-labs/sheprd/releases/download/v{ver}/{name}" -o "$work/{name}"
if [ "$(check_file "$work/{name}")" != "{sha}" ]; then
  echo "Verified SHA-256 mismatch for {name}" >&2
  exit 7
fi
mkdir -p "$dir" "$HOME/.local/bin"
chmod 755 "$work/{name}"
mv -f "$work/{name}" "$dir/.herdr-remote-control.part.$$"
mv -f "$dir/.herdr-remote-control.part.$$" "$dir/herdr-remote-control"
ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/herdr-remote-control"
ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/sheprd-remote-control"
echo "Installed verified sheprd-remote-control {ver}"
"#
    )
}

/// Stages `sheprd-acp-<ver>-linux-musl.tar.gz` and emits its embedded signed
/// `host-chat-manifest.json` and `host-chat-manifest.sig` for Ed25519 verification on the phone.
#[must_use]
pub fn fetch_linux_chat_manifest_script(version: &str) -> String {
    format!(
        r#"set -eu
stage_dir="$HOME/.local/share/herdr-remote-control/tmp"
mkdir -p "$stage_dir"
chmod 700 "$stage_dir"
tgz="$stage_dir/sheprd-acp-{version}-linux-musl.tar.gz"
curl -fsSL --connect-timeout 30 --max-time 300 \
  "https://github.com/sheprd-labs/sheprd/releases/download/v{version}/sheprd-acp-{version}-linux-musl.tar.gz" \
  -o "$tgz"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xzf "$tgz" -C "$work" host-chat-manifest.json host-chat-manifest.sig
printf 'MANIFEST_B64=%s\n' "$(base64 < "$work/host-chat-manifest.json" | tr -d '\r\n')"
printf 'SIG_B64=%s\n' "$(base64 < "$work/host-chat-manifest.sig" | tr -d '\r\n')"
"#
    )
}

/// Extracts `<target>/sheprd-acp` from the staged archive, verifies its SHA-256 against the
/// Ed25519-authenticated `host-chat-manifest.json`, and installs it atomically.
#[must_use]
pub fn install_verified_sheprd_linux_acp_script(asset: &VerifiedAsset, target: &str) -> String {
    let ver = &asset.version;
    let sha = &asset.sha256;
    format!(
        r#"set -eu
if command -v sha256sum >/dev/null 2>&1; then check_file() {{ sha256sum "$1" | cut -d' ' -f1; }}
elif command -v shasum >/dev/null 2>&1; then check_file() {{ shasum -a 256 "$1" | cut -d' ' -f1; }}
else echo "sha256sum or shasum is required" >&2; exit 6; fi

stage_dir="$HOME/.local/share/herdr-remote-control/tmp"
tgz="$stage_dir/sheprd-acp-{ver}-linux-musl.tar.gz"
work=$(mktemp -d)
trap 'rm -rf "$work" "$tgz"' EXIT
tar -xzf "$tgz" -C "$work" "{target}/sheprd-acp"
bin="$work/{target}/sheprd-acp"
if [ ! -f "$bin" ] || [ "$(check_file "$bin")" != "{sha}" ]; then
  echo "Verified SHA-256 mismatch for sheprd-acp" >&2
  exit 7
fi
dir="$HOME/.local/share/herdr-remote-control/bin/{ver}"
mkdir -p "$dir" "$HOME/.local/bin"
chmod 755 "$bin"
mv -f "$bin" "$dir/.sheprd-acp.part.$$"
mv -f "$dir/.sheprd-acp.part.$$" "$dir/sheprd-acp"
ln -sfn "$dir/sheprd-acp" "$HOME/.local/bin/sheprd-acp"
echo "Installed verified sheprd-acp {ver}"
"#
    )
}

/// Validates and renders `[remote]` relay config + starts `herdr-core` user service.
pub fn configure_services_script(os: RemoteOs, relays: &[RelayConfigEntry]) -> Result<String> {
    let mut toml_relays = String::new();
    for relay in relays {
        validate_relay_url(&relay.endpoint)?;
        if !toml_relays.is_empty() {
            toml_relays.push_str(", ");
        }
        toml_relays.push_str("{ endpoint = ");
        toml_relays.push_str(&toml_quote(&relay.endpoint));
        if let Some(name) = relay.name.as_deref().filter(|s| !s.is_empty()) {
            toml_relays.push_str(", name = ");
            toml_relays.push_str(&toml_quote(name));
        }
        if let Some(pin) = relay.pin.as_deref().filter(|s| !s.is_empty()) {
            toml_relays.push_str(", pin = ");
            toml_relays.push_str(&toml_quote(pin));
        }
        toml_relays.push_str(" }");
    }

    let relay_setup = if relays.is_empty() {
        String::new()
    } else {
        let relays_line = shell_quote(&format!("relays = [{toml_relays}]"));
        let reload_daemon = match os {
            RemoteOs::Linux => {
                r#"if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet sheprd-remote-control.service 2>/dev/null; then
    systemctl --user restart sheprd-remote-control.service || true
  fi"#
            }
            RemoteOs::Macos => {
                r#"uid=$(id -u)
  launchctl kickstart -k "gui/$uid/so.pen.herdr-gpui.remote" >/dev/null 2>&1 || true"#
            }
        };
        format!(
            r#"cfg_dir="${{XDG_CONFIG_HOME:-$HOME/.config}}/sheprd"
mkdir -p "$cfg_dir"
cfg="$cfg_dir/config-gpui.local.toml"
relays_line={relays_line}
wrote_relays=0
if [ ! -f "$cfg" ]; then
  printf '[remote]\n%s\n' "$relays_line" > "$cfg"
  wrote_relays=1
elif ! grep -Eq '^[[:space:]]*relays[[:space:]]*=' "$cfg"; then
  if grep -Eq '^[[:space:]]*\[remote\][[:space:]]*$' "$cfg"; then
    tmp=$(mktemp)
    awk -v line="$relays_line" '
      /^[[:space:]]*\[remote\][[:space:]]*$/ && !done {{ print; print line; done=1; next }}
      {{ print }}
    ' "$cfg" > "$tmp" && mv -f "$tmp" "$cfg"
  else
    printf '\n[remote]\n%s\n' "$relays_line" >> "$cfg"
  fi
  wrote_relays=1
fi
if [ "$wrote_relays" = "1" ]; then
  {reload_daemon}
fi
"#
        )
    };

    let service_setup = match os {
        RemoteOs::Linux => r#"uid=$(id -u)
if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -d "/run/user/$uid" ]; then
  export XDG_RUNTIME_DIR="/run/user/$uid"
fi
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && [ -S "/run/user/$uid/bus" ]; then
  export DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus"
fi
command -v loginctl >/dev/null 2>&1 && loginctl enable-linger "$(id -un)" >/dev/null 2>&1 || true

core_bin=$(command -v herdr-core || echo "$HOME/.local/bin/herdr-core")
if [ -x "$core_bin" ]; then
  if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
    unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    mkdir -p "$unit_dir"
    cat > "$unit_dir/herdr-core.service" <<UNIT
[Unit]
Description=Herdr Core Daemon
After=network-online.target

[Service]
Type=simple
ExecStart=$core_bin serve
Restart=always
RestartSec=2
Environment=PATH=$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin

[Install]
WantedBy=default.target
UNIT
    systemctl --user daemon-reload
    systemctl --user enable --now herdr-core.service
    echo "Started herdr-core systemd user service"
  else
    if ! pgrep -u "$uid" -x herdr-core >/dev/null 2>&1; then
      nohup "$core_bin" serve >/dev/null 2>&1 </dev/null &
      echo "Started herdr-core background process"
    fi
  fi
fi
"#
        .to_owned(),
        RemoteOs::Macos => r#"core_bin=$(command -v herdr-core || true)
for p in "$HOME/.local/bin/herdr-core" /Applications/Sheprd.app/Contents/MacOS/herdr-core "$HOME/Applications/Sheprd.app/Contents/MacOS/herdr-core" /opt/homebrew/bin/herdr-core /usr/local/bin/herdr-core; do
  if [ -z "$core_bin" ] && [ -x "$p" ]; then core_bin="$p"; fi
done
if [ -n "$core_bin" ] && [ -x "$core_bin" ]; then
  uid=$(id -u)
  plist="$HOME/Library/LaunchAgents/so.pen.herdr.core.plist"
  mkdir -p "$HOME/Library/LaunchAgents"
  if [ ! -f "$plist" ]; then
    cat > "$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>so.pen.herdr.core</string>
  <key>ProgramArguments</key>
  <array><string>$core_bin</string><string>serve</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
</dict>
</plist>
PLIST
  fi
  launchctl bootstrap "gui/$uid" "$plist" >/dev/null 2>&1 || launchctl kickstart "gui/$uid/so.pen.herdr.core" >/dev/null 2>&1 || true
  echo "Configured herdr-core LaunchAgent"
fi
"#
        .to_owned(),
    };

    Ok(format!(
        "set -eu\nexport PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH\"\n{relay_setup}{service_setup}"
    ))
}

/// Runs `sheprd-remote-control enroll` taking the enrollment JSON on stdin.
#[must_use]
pub fn enroll_script(os: RemoteOs) -> String {
    let env_setup = linux_systemd_env(os);
    format!(
        r#"set -eu
export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
{env_setup}
program=""
for p in "$HOME/.local/bin/sheprd-remote-control" "$HOME/.local/bin/herdr-remote-control" /Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control "$HOME/Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control" /usr/local/bin/sheprd-remote-control; do
  if [ -x "$p" ]; then program="$p"; break; fi
done
if [ -z "$program" ]; then
  program=$(command -v sheprd-remote-control || command -v herdr-remote-control || true)
fi
if [ -z "$program" ] || [ ! -x "$program" ]; then
  echo "sheprd-remote-control binary not found" >&2
  exit 127
fi
exec "$program" enroll
"#
    )
}

/// Runs `sheprd-remote-control relay-enroll` taking the signed `HostRelayRequest` JSON on stdin.
#[must_use]
pub fn relay_enroll_script(os: RemoteOs) -> String {
    let env_setup = linux_systemd_env(os);
    format!(
        r#"set -eu
export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
{env_setup}
program=""
for p in "$HOME/.local/bin/sheprd-remote-control" "$HOME/.local/bin/herdr-remote-control" /Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control "$HOME/Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control" /usr/local/bin/sheprd-remote-control; do
  if [ -x "$p" ]; then program="$p"; break; fi
done
if [ -z "$program" ]; then
  program=$(command -v sheprd-remote-control || command -v herdr-remote-control || true)
fi
if [ -z "$program" ] || [ ! -x "$program" ]; then
  echo "sheprd-remote-control binary not found" >&2
  exit 127
fi
exec "$program" relay-enroll
"#
    )
}

fn linux_systemd_env(os: RemoteOs) -> &'static str {
    match os {
        RemoteOs::Linux => {
            "uid=$(id -u)\n\
             if [ -z \"${XDG_RUNTIME_DIR:-}\" ] && [ -d \"/run/user/$uid\" ]; then export XDG_RUNTIME_DIR=\"/run/user/$uid\"; fi\n\
             if [ -z \"${DBUS_SESSION_BUS_ADDRESS:-}\" ] && [ -S \"/run/user/$uid/bus\" ]; then export DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$uid/bus\"; fi\n"
        }
        RemoteOs::Macos => "",
    }
}

fn validate_relay_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://")
        || trimmed.len() > 256
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Error::InvalidTarget(format!("invalid relay URL '{url}'")));
    }
    Ok(())
}

fn toml_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
