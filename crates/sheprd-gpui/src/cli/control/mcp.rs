//! `sheprd mcp`: serve MCP on stdio, or print a client's configuration.

use super::{Args, CliError, unknown};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpCommand {
    /// Speak MCP on standard input and output, for the client that started it.
    Serve,
    Gateway,
    Servers(Option<String>),
    Review {
        name: String,
        action: crate::control::protocol::app::McpAction,
    },
    /// What to paste into `client`'s settings, or every client's.
    Config {
        client: Option<McpClient>,
    },
}

/// MCP clients whose configuration `sheprd mcp config` prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpClient {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    Cursor,
}

impl McpClient {
    pub const ALL: &[Self] = &[
        Self::ClaudeCode,
        Self::ClaudeDesktop,
        Self::Codex,
        Self::Cursor,
    ];

    /// The `--client` value and JSON key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
        }
    }

    /// Where the snippet goes, for a person.
    pub const fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code (run in a terminal)",
            Self::ClaudeDesktop => "Claude Desktop (claude_desktop_config.json)",
            Self::Codex => "Codex (~/.codex/config.toml)",
            Self::Cursor => "Cursor (~/.cursor/mcp.json)",
        }
    }
}

pub(super) fn mcp(args: &mut Args) -> Result<McpCommand, CliError> {
    let Some(verb) = args.verb() else {
        return Ok(McpCommand::Serve);
    };
    Ok(match verb.to_str() {
        Some("serve") => McpCommand::Serve,
        Some("gateway") => McpCommand::Gateway,
        Some("servers") => {
            use crate::control::protocol::app::McpAction;
            let op = args.required_text("operation")?;
            if op == "list" {
                return Ok(McpCommand::Servers(None));
            }
            if op == "status" {
                return Ok(McpCommand::Servers(args.optional_text()?));
            }
            let name = args.required_text("server name")?;
            if !sheprd_mcp::gateway::valid_name(&name) {
                return Err(CliError::InvalidValue("server name"));
            }
            let action = match op.as_str() {
                "add" => McpAction::Add {
                    target: args.required_text("URL or executable")?,
                    args: args
                        .trailing()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|arg| {
                            arg.into_string()
                                .map_err(|_| CliError::InvalidValue("command argument"))
                        })
                        .collect::<Result<_, _>>()?,
                },
                "enable" => McpAction::Enable,
                "disable" => McpAction::Disable,
                "remove" => McpAction::Remove,
                "sign-in" => McpAction::SignIn,
                "sign-out" => McpAction::SignOut,
                "share" => McpAction::Share,
                _ => return Err(CliError::InvalidValue("MCP server operation")),
            };
            McpCommand::Review { name, action }
        }
        Some("config") => {
            let client = args
                .text_option("--client")?
                .map(|key| {
                    McpClient::ALL
                        .iter()
                        .copied()
                        .find(|client| client.key() == key)
                        .ok_or(CliError::InvalidValue(
                            "--client claude-code|claude-desktop|codex|cursor",
                        ))
                })
                .transpose()?;
            McpCommand::Config { client }
        }
        _ => return Err(unknown("mcp", verb)),
    })
}
