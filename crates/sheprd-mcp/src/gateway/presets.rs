//! Curated MCP server presets shared by Settings > Browser and Settings > MCP.
use super::{Auth, Server};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// On Windows Node.js installs `npx.cmd`, which `CreateProcessW` only invokes
/// through the `.cmd` extension.
const NPX_COMMAND: &str = if cfg!(windows) { "npx.cmd" } else { "npx" };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetCategory {
    Browser,
    Productivity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetKind {
    Http {
        url: &'static str,
    },
    Command {
        command: &'static str,
        args: &'static [&'static str],
        /// Exact npm package name in `args` that identifies this preset even
        /// after the user adds flags such as `--headless`.
        package: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub category: PresetCategory,
    pub kind: PresetKind,
    pub docs_url: &'static str,
    pub install_url: Option<&'static str>,
    pub runtime_url: Option<&'static str>,
}

pub const PLAYWRIGHT: Preset = Preset {
    id: "playwright",
    name: "Playwright MCP",
    category: PresetCategory::Browser,
    kind: PresetKind::Command {
        command: NPX_COMMAND,
        args: &["-y", "@playwright/mcp@0.0.87"],
        package: "@playwright/mcp",
    },
    docs_url: "https://github.com/microsoft/playwright-mcp",
    install_url: None,
    runtime_url: Some("https://nodejs.org/"),
};

pub const BROWSER_MCP: Preset = Preset {
    id: "browsermcp",
    name: "Browser MCP",
    category: PresetCategory::Browser,
    kind: PresetKind::Command {
        command: NPX_COMMAND,
        args: &["-y", "@browsermcp/mcp@2.5.0"],
        package: "@browsermcp/mcp",
    },
    docs_url: "https://docs.browsermcp.io/",
    install_url: Some(
        "https://chromewebstore.google.com/detail/browser-mcp-automate-your/bjfgambnhccakkhmkepdoekmckoijdlc",
    ),
    runtime_url: Some("https://nodejs.org/"),
};

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "linear",
        name: "Linear",
        category: PresetCategory::Productivity,
        kind: PresetKind::Http {
            url: "https://mcp.linear.app/mcp",
        },
        docs_url: "https://linear.app/docs/mcp",
        install_url: None,
        runtime_url: None,
    },
    Preset {
        id: "notion",
        name: "Notion",
        category: PresetCategory::Productivity,
        kind: PresetKind::Http {
            url: "https://mcp.notion.com/mcp",
        },
        docs_url: "https://developers.notion.com/docs/mcp",
        install_url: None,
        runtime_url: None,
    },
    PLAYWRIGHT,
    BROWSER_MCP,
];

pub const BROWSER_PRESETS: &[Preset] = &[PLAYWRIGHT, BROWSER_MCP];

fn package_arg_matches(arg: &str, package: &str) -> bool {
    arg == package
        || arg
            .strip_prefix(package)
            .is_some_and(|rest| rest.starts_with('@'))
}

impl Preset {
    pub fn to_server(self) -> Server {
        match self.kind {
            PresetKind::Http { url } => Server {
                name: self.id.into(),
                url: Some(url.into()),
                auth: Auth::Oauth,
                enabled: true,
                ..Server::default()
            },
            PresetKind::Command { command, args, .. } => Server {
                name: self.id.into(),
                command: Some(command.into()),
                args: args.iter().map(|arg| (*arg).into()).collect(),
                auth: Auth::None,
                enabled: true,
                ..Server::default()
            },
        }
    }

    pub fn uses_npx(self) -> bool {
        matches!(
            self.kind,
            PresetKind::Command {
                command: "npx" | "npx.cmd",
                ..
            }
        )
    }

    pub fn target_display(self) -> String {
        match self.kind {
            PresetKind::Http { url } => url.into(),
            PresetKind::Command { command, args, .. } => {
                if args.is_empty() {
                    command.into()
                } else {
                    format!("{command} {}", args.join(" "))
                }
            }
        }
    }

    pub fn matches_server(self, server: &Server) -> bool {
        match self.kind {
            PresetKind::Http { url } => {
                server.command.is_none() && server.url.as_deref() == Some(url)
            }
            PresetKind::Command { package, .. } => {
                server.url.is_none()
                    && server.command.is_some()
                    && server
                        .args
                        .iter()
                        .any(|arg| package_arg_matches(arg, package))
            }
        }
    }

    pub fn matches_query(self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        self.name.to_ascii_lowercase().contains(query)
            || self.id.contains(query)
            || self.target_display().to_ascii_lowercase().contains(query)
            || match self.category {
                PresetCategory::Browser => "browser".contains(query),
                PresetCategory::Productivity => false,
            }
    }
}

/// Checks whether `program` exists on Sheprd's GUI `PATH` (`local_path`).
/// Call off the UI thread.
pub fn command_available(program: &str) -> bool {
    resolve_command_in(program, &sheprd_client::local_path::local_path()).is_some()
}

pub(crate) fn resolve_command_in(program: &str, path_env: &OsStr) -> Option<PathBuf> {
    #[cfg(windows)]
    let extensions: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(str::to_owned)
        .collect();
    #[cfg(not(windows))]
    let extensions: Vec<String> = Vec::new();
    resolve_command_with_extensions(program, path_env, &extensions)
}

pub(crate) fn resolve_command_with_extensions(
    program: &str,
    path_env: &OsStr,
    extensions: &[String],
) -> Option<PathBuf> {
    if program.trim().is_empty() {
        return None;
    }
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }
    for dir in std::env::split_paths(path_env) {
        let direct = dir.join(program);
        if is_executable_file(&direct) {
            return Some(direct);
        }
        for ext in extensions {
            let with_ext = dir.join(format!("{program}{ext}"));
            if is_executable_file(&with_ext) {
                return Some(with_ext);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}
