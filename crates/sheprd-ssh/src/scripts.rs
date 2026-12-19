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

/// Installs and verifies `sheprd-remote-control` and `sheprd-acp` (no root required).
#[must_use]
pub fn install_sheprd_script(os: RemoteOs, arch: RemoteArch) -> String {
    match os {
        RemoteOs::Linux => {
            let target = arch.linux_musl_target();
            format!(
                r#"set -eu
export PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
if command -v sha256sum >/dev/null 2>&1; then check_file() {{ sha256sum "$1" | cut -d' ' -f1; }}
elif command -v shasum >/dev/null 2>&1; then check_file() {{ shasum -a 256 "$1" | cut -d' ' -f1; }}
else echo "sha256sum or shasum is required" >&2; exit 6; fi

latest_url=$(curl -fsSLI -o /dev/null -w '%{{url_effective}}' https://github.com/sheprd-labs/sheprd/releases/latest)
tag="${{latest_url##*/}}"
ver="${{tag#v}}"
if [ -z "$ver" ] || [ "$ver" = "latest" ]; then
  echo "Could not resolve latest Sheprd release" >&2
  exit 1
fi
dir="$HOME/.local/share/herdr-remote-control/bin/$ver"
if [ -x "$dir/herdr-remote-control" ] && [ -x "$dir/sheprd-acp" ]; then
  mkdir -p "$HOME/.local/bin"
  ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/herdr-remote-control"
  ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/sheprd-remote-control"
  ln -sfn "$dir/sheprd-acp" "$HOME/.local/bin/sheprd-acp"
  echo "Sheprd $ver already installed"
  exit 0
fi

base="https://github.com/sheprd-labs/sheprd/releases/download/$tag"
rc_bin="sheprd-remote-control-${{ver}}-{target}"
acp_tgz="sheprd-acp-${{ver}}-linux-musl.tar.gz"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "Downloading Sheprd $ver for {target}..."
curl -fsSL --connect-timeout 30 --max-time 300 "$base/SHA256SUMS" -o "$work/SHA256SUMS"
curl -fsSL --connect-timeout 30 --max-time 300 "$base/$rc_bin" -o "$work/$rc_bin"
curl -fsSL --connect-timeout 30 --max-time 300 "$base/$acp_tgz" -o "$work/$acp_tgz"

expected_rc=$(awk -v f="$rc_bin" '$2 == f || $2 == ("*" f) {{print $1; exit}}' "$work/SHA256SUMS")
expected_acp=$(awk -v f="$acp_tgz" '$2 == f || $2 == ("*" f) {{print $1; exit}}' "$work/SHA256SUMS")
if [ -z "$expected_rc" ] || [ "$(check_file "$work/$rc_bin")" != "$expected_rc" ]; then
  echo "Checksum mismatch for $rc_bin" >&2
  exit 7
fi
if [ -z "$expected_acp" ] || [ "$(check_file "$work/$acp_tgz")" != "$expected_acp" ]; then
  echo "Checksum mismatch for $acp_tgz" >&2
  exit 7
fi

mkdir -p "$dir" "$HOME/.local/bin" "$work/acp"
chmod 755 "$work/$rc_bin"
mv -f "$work/$rc_bin" "$dir/.herdr-remote-control.part.$$"
mv -f "$dir/.herdr-remote-control.part.$$" "$dir/herdr-remote-control"

tar -xzf "$work/$acp_tgz" -C "$work/acp"
acp_found=$(find "$work/acp" -type f \( -name "sheprd-acp*{target}*" -o -name "sheprd-acp" \) | head -n 1)
if [ -n "$acp_found" ]; then
  chmod 755 "$acp_found"
  mv -f "$acp_found" "$dir/.sheprd-acp.part.$$"
  mv -f "$dir/.sheprd-acp.part.$$" "$dir/sheprd-acp"
  ln -sfn "$dir/sheprd-acp" "$HOME/.local/bin/sheprd-acp"
fi
ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/herdr-remote-control"
ln -sfn "$dir/herdr-remote-control" "$HOME/.local/bin/sheprd-remote-control"
echo "Installed Sheprd $ver"
"#
            )
        }
        RemoteOs::Macos => {
            r#"set -eu
export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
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

latest_url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' https://github.com/sheprd-labs/sheprd/releases/latest)
tag="${latest_url##*/}"
ver="${tag#v}"
if [ -z "$ver" ] || [ "$ver" = "latest" ]; then
  echo "Could not resolve latest Sheprd release" >&2
  exit 1
fi
base="https://github.com/sheprd-labs/sheprd/releases/download/$tag"
app_tgz="sheprd-${ver}-macos-universal.app.tar.gz"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "Downloading Sheprd $ver for macOS..."
curl -fsSL --connect-timeout 30 --max-time 600 "$base/SHA256SUMS" -o "$work/SHA256SUMS"
curl -fsSL --connect-timeout 30 --max-time 600 "$base/$app_tgz" -o "$work/$app_tgz"
expected=$(awk -v f="$app_tgz" '$2 == f || $2 == ("*" f) {print $1; exit}' "$work/SHA256SUMS")
got=$(shasum -a 256 "$work/$app_tgz" | cut -d' ' -f1)
if [ -z "$expected" ] || [ "$got" != "$expected" ]; then
  echo "Checksum mismatch for $app_tgz" >&2
  exit 7
fi
mkdir -p "$work/unpack" "$HOME/Applications" "$HOME/.local/bin"
tar -xzf "$work/$app_tgz" -C "$work/unpack"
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
echo "Installed Sheprd $ver to $app"
"#
            .to_owned()
        }
    }
}

/// Optional coding-agent installer (only installs missing selected agents).
#[must_use]
pub fn install_agents_script(os: RemoteOs, arch: RemoteArch, agents: &[CodingAgent]) -> String {
    if agents.is_empty() {
        return "echo 'No coding agents selected'\n".to_owned();
    }
    let node_arch = arch.node_arch();
    let mut script = String::from(
        "set -u\n\
         export PATH=\"$HOME/.local/bin:$HOME/.opencode/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH\"\n\
         mkdir -p \"$HOME/.local/bin\"\n",
    );
    let mut npm_pkgs: Vec<&'static str> = Vec::new();
    for agent in agents {
        match agent {
            CodingAgent::Claude => {
                npm_pkgs.push("@agentclientprotocol/claude-agent-acp@0.115.0");
            }
            CodingAgent::Codex => {
                npm_pkgs.push("@openai/codex@0.174.0");
                npm_pkgs.push("@agentclientprotocol/codex-acp@2.13.0");
            }
            CodingAgent::Copilot => npm_pkgs.push("@github/copilot@1.0.121"),
            CodingAgent::Gemini => npm_pkgs.push("@google/gemini-cli@0.72.0"),
            CodingAgent::Pi => {
                npm_pkgs.push("@mariozechner/pi-coding-agent@0.73.1");
                npm_pkgs.push("pi-acp@0.0.35");
            }
            CodingAgent::Opencode | CodingAgent::Kimi => {}
        }
    }
    if !npm_pkgs.is_empty() && os == RemoteOs::Linux {
        let node_sha = match arch {
            RemoteArch::X86_64 => {
                "c54118104acc524633b5abe106bbf44a53126ec8b4e5fa105cb92b5d7de8a1a1"
            }
            RemoteArch::Aarch64 => {
                "8bd3dc69eee8f3f226315a80d7d1d4faccf217a4c8fae500168ac2e38f3bdba3"
            }
        };
        script.push_str(&format!(
            "if ! command -v npm >/dev/null 2>&1; then\n\
               echo 'Installing Node.js 22 for coding agents...'\n\
               tmp=$(mktemp)\n\
               if curl -fsSL 'https://nodejs.org/dist/v22.23.5/node-v22.23.5-linux-{node_arch}.tar.gz' -o \"$tmp\" && [ \"$(sha256sum \"$tmp\" | cut -d' ' -f1)\" = '{node_sha}' ]; then\n\
                 tar -xzf \"$tmp\" -C \"$HOME/.local\" --strip-components=1\n\
               fi\n\
               rm -f \"$tmp\"\n\
             fi\n"
        ));
    }
    if !npm_pkgs.is_empty() {
        script.push_str(&format!(
            "if command -v npm >/dev/null 2>&1; then\n\
               echo 'Installing agent npm packages...'\n\
               npm install --ignore-scripts -g --prefix \"$HOME/.local\" {} || true\n\
             else\n\
               echo 'npm not found; skipping npm-based coding agents'\n\
             fi\n",
            npm_pkgs.join(" ")
        ));
    }
    if os == RemoteOs::Linux {
        for agent in agents {
            match agent {
                CodingAgent::Claude => {
                    let sha = match arch {
                        RemoteArch::X86_64 => {
                            "a2df1f41bb00250992926420d0063f89b127cb81abdd284dbefb80c50ff1d026"
                        }
                        RemoteArch::Aarch64 => {
                            "50c305fcb8912851ce774429131d94ed6f84edbe3d8d0ed7a59dade5d893acc0"
                        }
                    };
                    script.push_str(&format!(
                        "if ! command -v claude >/dev/null 2>&1; then\n\
                           echo 'Installing Claude Code...'\n\
                           tmp=$(mktemp)\n\
                           if curl -fsSL 'https://downloads.claude.ai/claude-code-releases/2.1.332/linux-{node_arch}/claude' -o \"$tmp\" && [ \"$(sha256sum \"$tmp\" | cut -d' ' -f1)\" = '{sha}' ]; then\n\
                             chmod 755 \"$tmp\" && mv -f \"$tmp\" \"$HOME/.local/bin/claude\"\n\
                           else rm -f \"$tmp\"; fi\n\
                         fi\n"
                    ));
                }
                CodingAgent::Opencode => {
                    let sha = match arch {
                        RemoteArch::X86_64 => {
                            "51a439e5522d4dd05c2ac8e97cf3cfddeffdc3d4116f644acb901741d940fdff"
                        }
                        RemoteArch::Aarch64 => {
                            "d9728b00903624972871c9c19d5c66a1851f8499d532c93666acf5a465454a5e"
                        }
                    };
                    script.push_str(&format!(
                        "if ! command -v opencode >/dev/null 2>&1; then\n\
                           echo 'Installing OpenCode...'\n\
                           tmp=$(mktemp)\n\
                           if curl -fsSL 'https://github.com/anomalyco/opencode/releases/download/v2.4.5/opencode-linux-{node_arch}.tar.gz' -o \"$tmp\" && [ \"$(sha256sum \"$tmp\" | cut -d' ' -f1)\" = '{sha}' ]; then\n\
                             tar -xzf \"$tmp\" -C \"$HOME/.local/bin\" opencode || true\n\
                           fi\n\
                           rm -f \"$tmp\"\n\
                         fi\n"
                    ));
                }
                CodingAgent::Kimi => {
                    let uv_triple = match arch {
                        RemoteArch::X86_64 => "x86_64-unknown-linux-gnu",
                        RemoteArch::Aarch64 => "aarch64-unknown-linux-gnu",
                    };
                    let uv_sha = match arch {
                        RemoteArch::X86_64 => {
                            "f5721ccf97321af0b405ca7d615a830a332848e3dfb293bcd93e95c829ab37a9"
                        }
                        RemoteArch::Aarch64 => {
                            "0fde2c32458c8679c6abfd391a99a3c313527d777859ac2331aa9882bff0aa9e"
                        }
                    };
                    script.push_str(&format!(
                        "if ! command -v kimi >/dev/null 2>&1; then\n\
                           if ! command -v uv >/dev/null 2>&1; then\n\
                             tmp=$(mktemp)\n\
                             if curl -fsSL 'https://github.com/astral-sh/uv/releases/download/0.13.13/uv-{uv_triple}.tar.gz' -o \"$tmp\" && [ \"$(sha256sum \"$tmp\" | cut -d' ' -f1)\" = '{uv_sha}' ]; then\n\
                               tar -xzf \"$tmp\" -C \"$HOME/.local/bin\" --strip-components=1 || true\n\
                             fi\n\
                             rm -f \"$tmp\"\n\
                           fi\n\
                           command -v uv >/dev/null 2>&1 && uv tool install --python 3.12 'kimi-cli==1.52.0' || true\n\
                         fi\n"
                    ));
                }
                CodingAgent::Codex
                | CodingAgent::Copilot
                | CodingAgent::Gemini
                | CodingAgent::Pi => {}
            }
        }
    }
    script.push_str("echo 'Coding agents step complete'\n");
    script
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
