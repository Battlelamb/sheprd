//! Optional coding-agent installation script generator for Linux and macOS hosts.
//!
//! Every selected agent checks whether its executable is already on `PATH` before
//! installing, so existing installations are never downgraded or overwritten.
//! Direct downloads verify compile-time pinned SHA-256 checksums, and any missing
//! requested agent at the end of the step fails explicitly instead of succeeding silently.

use crate::scripts::{CodingAgent, RemoteArch, RemoteOs};

/// Generates an idempotent POSIX shell script that installs only missing selected agents
/// on both Linux and macOS, verifying SHA-256 checksums and failing if a selected agent
/// cannot be installed.
#[must_use]
pub fn install_agents_script(os: RemoteOs, arch: RemoteArch, agents: &[CodingAgent]) -> String {
    if agents.is_empty() {
        return "echo 'No coding agents selected'\n".to_owned();
    }
    let node_arch = arch.node_arch();
    let mut script = String::from(
        "set -eu\n\
         export PATH=\"$HOME/.local/bin:$HOME/.opencode/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH\"\n\
         mkdir -p \"$HOME/.local/bin\"\n\
         if command -v sha256sum >/dev/null 2>&1; then check_file() { sha256sum \"$1\" | cut -d' ' -f1; }\n\
         elif command -v shasum >/dev/null 2>&1; then check_file() { shasum -a 256 \"$1\" | cut -d' ' -f1; }\n\
         else echo 'sha256sum or shasum is required' >&2; exit 6; fi\n\
         npm_pkgs=\"\"\n",
    );

    let mut needs_npm_check = false;
    let mut required_bins: Vec<&'static str> = Vec::new();

    // Check each npm-backed binary individually so existing versions are never replaced.
    for agent in agents {
        match agent {
            CodingAgent::Claude => {
                needs_npm_check = true;
                required_bins.push("claude");
                script.push_str(
                    "if ! command -v claude-agent-acp >/dev/null 2>&1; then npm_pkgs=\"$npm_pkgs @agentclientprotocol/claude-agent-acp@0.115.0\"; fi\n",
                );
            }
            CodingAgent::Codex => {
                needs_npm_check = true;
                required_bins.push("codex");
                script.push_str(
                    "if ! command -v codex >/dev/null 2>&1; then npm_pkgs=\"$npm_pkgs @openai/codex@0.174.0\"; fi\n\
                     if ! command -v codex-acp >/dev/null 2>&1; then npm_pkgs=\"$npm_pkgs @agentclientprotocol/codex-acp@2.13.0\"; fi\n",
                );
            }
            CodingAgent::Copilot => {
                needs_npm_check = true;
                required_bins.push("copilot");
                script.push_str(
                    "if ! command -v copilot >/dev/null 2>&1; then npm_pkgs=\"$npm_pkgs @github/copilot@1.0.121\"; fi\n",
                );
            }
            CodingAgent::Gemini => {
                needs_npm_check = true;
                required_bins.push("gemini");
                script.push_str(
                    "if ! command -v gemini >/dev/null 2>&1; then npm_pkgs=\"$npm_pkgs @google/gemini-cli@0.72.0\"; fi\n",
                );
            }
            CodingAgent::Pi => {
                needs_npm_check = true;
                required_bins.push("pi");
                script.push_str(
                    "if ! command -v pi >/dev/null 2>&1; then npm_pkgs=\"$npm_pkgs @mariozechner/pi-coding-agent@0.73.1\"; fi\n\
                     if ! command -v pi-acp >/dev/null 2>&1; then npm_pkgs=\"$npm_pkgs pi-acp@0.0.35\"; fi\n",
                );
            }
            CodingAgent::Opencode => required_bins.push("opencode"),
            CodingAgent::Kimi => required_bins.push("kimi"),
        }
    }

    if needs_npm_check {
        let (node_os, node_sha) = match (os, arch) {
            (RemoteOs::Linux, RemoteArch::X86_64) => (
                "linux",
                "c54118104acc524633b5abe106bbf44a53126ec8b4e5fa105cb92b5d7de8a1a1",
            ),
            (RemoteOs::Linux, RemoteArch::Aarch64) => (
                "linux",
                "8bd3dc69eee8f3f226315a80d7d1d4faccf217a4c8fae500168ac2e38f3bdba3",
            ),
            (RemoteOs::Macos, RemoteArch::X86_64) => (
                "darwin",
                "c53383238206b9ae4db23c5d8a63645e2e753bec8ab51a49cc81939aa64e9422",
            ),
            (RemoteOs::Macos, RemoteArch::Aarch64) => (
                "darwin",
                "e7131995759b61a0170b646010d2ad35a5d37b4cb0d471f3e8317eac6f742f3d",
            ),
        };
        script.push_str(&format!(
            "if [ -n \"$npm_pkgs\" ]; then\n\
               if ! command -v npm >/dev/null 2>&1; then\n\
                 echo 'Installing Node.js 22 for coding agents...'\n\
                 tmp=$(mktemp)\n\
                 curl -fsSL 'https://nodejs.org/dist/v22.23.5/node-v22.23.5-{node_os}-{node_arch}.tar.gz' -o \"$tmp\"\n\
                 if [ \"$(check_file \"$tmp\")\" != '{node_sha}' ]; then\n\
                   rm -f \"$tmp\"; echo 'Checksum mismatch for Node.js archive' >&2; exit 7\n\
                 fi\n\
                 tar -xzf \"$tmp\" -C \"$HOME/.local\" --strip-components=1\n\
                 rm -f \"$tmp\"\n\
               fi\n\
               echo \"Installing missing agent packages:$npm_pkgs\"\n\
               # shellcheck disable=SC2086\n\
               npm install --ignore-scripts -g --prefix \"$HOME/.local\" $npm_pkgs\n\
             fi\n"
        ));
    }

    for agent in agents {
        match agent {
            CodingAgent::Claude => {
                let (plat, sha) = match (os, arch) {
                    (RemoteOs::Linux, RemoteArch::X86_64) => (
                        "linux-x64",
                        "a2df1f41bb00250992926420d0063f89b127cb81abdd284dbefb80c50ff1d026",
                    ),
                    (RemoteOs::Linux, RemoteArch::Aarch64) => (
                        "linux-arm64",
                        "50c305fcb8912851ce774429131d94ed6f84edbe3d8d0ed7a59dade5d893acc0",
                    ),
                    (RemoteOs::Macos, RemoteArch::X86_64) => (
                        "darwin-x64",
                        "3ceb285194091d45b150561ac5d58ab5a58cddcdc6d086f883039a652c037cfa",
                    ),
                    (RemoteOs::Macos, RemoteArch::Aarch64) => (
                        "darwin-arm64",
                        "5b8214f8f082f3187420b27b4063b9b4f4d9412cd66ea436d6d1966ad582700f",
                    ),
                };
                script.push_str(&format!(
                    "if ! command -v claude >/dev/null 2>&1; then\n\
                       echo 'Installing Claude Code...'\n\
                       tmp=$(mktemp)\n\
                       curl -fsSL 'https://downloads.claude.ai/claude-code-releases/2.1.332/{plat}/claude' -o \"$tmp\"\n\
                       if [ \"$(check_file \"$tmp\")\" != '{sha}' ]; then\n\
                         rm -f \"$tmp\"; echo 'Checksum mismatch for Claude Code' >&2; exit 7\n\
                       fi\n\
                       chmod 755 \"$tmp\" && mv -f \"$tmp\" \"$HOME/.local/bin/claude\"\n\
                     fi\n"
                ));
            }
            CodingAgent::Opencode => match os {
                RemoteOs::Linux => {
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
                           curl -fsSL 'https://github.com/anomalyco/opencode/releases/download/v2.4.5/opencode-linux-{node_arch}.tar.gz' -o \"$tmp\"\n\
                           if [ \"$(check_file \"$tmp\")\" != '{sha}' ]; then\n\
                             rm -f \"$tmp\"; echo 'Checksum mismatch for OpenCode' >&2; exit 7\n\
                           fi\n\
                           tar -xzf \"$tmp\" -C \"$HOME/.local/bin\" opencode\n\
                           chmod 755 \"$HOME/.local/bin/opencode\"\n\
                           rm -f \"$tmp\"\n\
                         fi\n"
                    ));
                }
                RemoteOs::Macos => {
                    let (asset, sha) = match arch {
                        RemoteArch::X86_64 => (
                            "opencode-darwin-x64.zip",
                            "22dd67fc7d02acae1e9d0a3241fc39212aad43357bfee97bd2344f8da2bf1c86",
                        ),
                        RemoteArch::Aarch64 => (
                            "opencode-darwin-arm64.zip",
                            "97077ee772f5ec5f6a5ab9c8365b1022c3fe83368f4aec83d38eb544dfb3400e",
                        ),
                    };
                    script.push_str(&format!(
                        "if ! command -v opencode >/dev/null 2>&1; then\n\
                           echo 'Installing OpenCode for macOS...'\n\
                           tmp=$(mktemp)\n\
                           curl -fsSL 'https://github.com/anomalyco/opencode/releases/download/v2.4.5/{asset}' -o \"$tmp\"\n\
                           if [ \"$(check_file \"$tmp\")\" != '{sha}' ]; then\n\
                             rm -f \"$tmp\"; echo 'Checksum mismatch for OpenCode' >&2; exit 7\n\
                           fi\n\
                           unzip -oq \"$tmp\" opencode -d \"$HOME/.local/bin\"\n\
                           chmod 755 \"$HOME/.local/bin/opencode\"\n\
                           rm -f \"$tmp\"\n\
                         fi\n"
                    ));
                }
            },
            CodingAgent::Kimi => {
                let (uv_triple, uv_sha) = match (os, arch) {
                    (RemoteOs::Linux, RemoteArch::X86_64) => (
                        "x86_64-unknown-linux-gnu",
                        "f5721ccf97321af0b405ca7d615a830a332848e3dfb293bcd93e95c829ab37a9",
                    ),
                    (RemoteOs::Linux, RemoteArch::Aarch64) => (
                        "aarch64-unknown-linux-gnu",
                        "0fde2c32458c8679c6abfd391a99a3c313527d777859ac2331aa9882bff0aa9e",
                    ),
                    (RemoteOs::Macos, RemoteArch::X86_64) => (
                        "x86_64-apple-darwin",
                        "3d03adbdd9f943190a6cc21042396d084f5389a2f2fdeea947616ed8f39d90f5",
                    ),
                    (RemoteOs::Macos, RemoteArch::Aarch64) => (
                        "aarch64-apple-darwin",
                        "9e859ab62a9ad9a37ad8f33bb6982fd1529f1d6cd166355b77eb30fec703a5e5",
                    ),
                };
                script.push_str(&format!(
                    "if ! command -v kimi >/dev/null 2>&1; then\n\
                       if ! command -v uv >/dev/null 2>&1; then\n\
                         echo 'Installing uv for Kimi...'\n\
                         tmp=$(mktemp)\n\
                         curl -fsSL 'https://github.com/astral-sh/uv/releases/download/0.13.13/uv-{uv_triple}.tar.gz' -o \"$tmp\"\n\
                         if [ \"$(check_file \"$tmp\")\" != '{uv_sha}' ]; then\n\
                           rm -f \"$tmp\"; echo 'Checksum mismatch for uv' >&2; exit 7\n\
                         fi\n\
                         tar -xzf \"$tmp\" -C \"$HOME/.local/bin\" --strip-components=1\n\
                         rm -f \"$tmp\"\n\
                       fi\n\
                       echo 'Installing Kimi...'\n\
                       uv tool install --python 3.12 'kimi-cli==1.52.0'\n\
                     fi\n"
                ));
            }
            CodingAgent::Codex | CodingAgent::Copilot | CodingAgent::Gemini | CodingAgent::Pi => {}
        }
    }

    // Fail explicitly if any selected agent is still missing after installation.
    script.push_str("missing=\"\"\n");
    for bin in required_bins {
        script.push_str(&format!(
            "command -v {bin} >/dev/null 2>&1 || missing=\"$missing {bin}\"\n"
        ));
    }
    script.push_str(
        "if [ -n \"$missing\" ]; then\n\
           echo \"Failed to install requested coding agents:$missing\" >&2\n\
           exit 8\n\
         fi\n\
         echo 'Coding agents step complete'\n",
    );
    script
}
