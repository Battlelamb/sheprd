//! `sheprd mcp`: Sheprd as a Model Context Protocol server over stdio
//! (`docs/mcp-plan.md`). An MCP client starts it; each tool call becomes
//! the control-socket request the matching `sheprd` command sends, marked
//! as relayed (`Via::Mcp`), so the app applies the same targeting, bounds,
//! and dialogs, and refuses it while `[features] mcp` is off.
//!
//! The switch is read here too, from the config file, before every listing
//! and call: some tools (memory, checkpoints) need no app, so the app's
//! refusal cannot be all that gates them.

mod arguments;
mod error;
mod machines;
mod picture;
pub(crate) mod setup;
mod tools;

use crate::cli::control::{ControlCommand, McpCommand};
use crate::control::protocol::Via;
use crate::control::{Context, Output};
use arguments::Arguments;
pub(crate) use error::Error;
use machines::Machines;
use sheprd_mcp::{Call, Handler, ServerInfo, Tool, ToolResult, UnknownTool};
use std::{cell::RefCell, io, process::ExitCode, rc::Rc, sync::OnceLock};

// A client name `sheprd_mcp` keeps always fits the control protocol.
const _: () = assert!(sheprd_mcp::MAX_CLIENT_NAME <= crate::control::protocol::MAX_CLIENT_NAME);

/// The longest error text a tool returns, as the CLI prints at most.
const MAX_ERROR: usize = 4096;

const ON: &str = "Sheprd is the app this agent's terminals run in. These tools read and drive what only Sheprd shows or keeps: its windows and tabs, browser pages and the user's notes on them, worktrees, pull requests, repository memory, and checkpoints. Search memory before a task and add what the next agent would otherwise have to find out again. checkpoint_restore, worktree_create, fan_out, and teleport only open Sheprd's own dialog, where the user decides; memory_forget removes an entry at once, so use it only for entries that are wrong.";
const OFF: &str = "Sheprd's MCP server is off, so it offers no tools. The user turns it on in Sheprd's Settings > General (MCP server); reconnect afterwards to see the tools.";

/// Which of `sheprd mcp`'s switches are on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Switches {
    /// `[features] mcp`: any tool at all.
    mcp: bool,
    /// `[features] mcp_machines`: the virtual machine tools too.
    machines: bool,
}

/// Serves MCP on standard input and output until the client closes them.
pub(crate) fn serve() -> ExitCode {
    let handler = Sheprd::new(switches, crate::control::dispatch);
    let machines = Rc::clone(&handler.machines);
    let input = io::BufReader::new(io::stdin());
    let served = sheprd_mcp::serve(server_info(), input, io::stdout(), handler);
    release(&machines, crate::control::dispatch);
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Standard output belongs to the protocol.
            eprintln!("{}", crate::Error::from(Error::from(error)));
            ExitCode::from(crate::control::exit::REFUSED)
        }
    }
}

/// `sheprd mcp ...` other than serving, as `dispatch` runs it.
pub(crate) fn command(command: McpCommand) -> crate::Result<Output> {
    match command {
        McpCommand::Servers(name) => {
            let config = sheprd_mcp::gateway::Config::local().map_err(Error::from)?;
            let settings = config.read().map_err(Error::from)?;
            if let Some(name) = name.as_ref() {
                settings.find(name).map_err(Error::from)?;
            }
            let cache = sheprd_mcp::gateway::connections(&config).ok();
            let mut lines = Vec::new();
            let mut rows = Vec::new();
            for record in settings
                .active()
                .filter(|r| name.as_ref().is_none_or(|n| n == &r.server.name))
            {
                let server = &record.server;
                let status = if !settings.trusted(record) {
                    "approval required"
                } else if !server.enabled {
                    "disabled"
                } else if !config.signed_in(record).map_err(Error::from)? {
                    "sign-in required"
                } else {
                    "enabled"
                };
                lines.push(format!("{}  {status}", server.name));
                let revision = settings.revision(record).map_err(Error::from)?;
                let inventory: Vec<_> = cache
                    .iter()
                    .flat_map(|v| &v.inventory)
                    .filter(|item| item.revision == revision)
                    .collect();
                rows.push(serde_json::json!({
                    "name":server.name, "enabled":server.enabled, "status":status,
                    "auth":server.auth, "shared":record.shared, "home":record.home,
                    "agents":server.agents, "tools":server.tools, "policy":settings.policy(record),
                    "gateway_online":cache.is_some(), "inventory":inventory,
                }));
            }
            Output::data(lines.join("\n"), &rows)
        }
        McpCommand::Gateway | McpCommand::Review { .. } | McpCommand::Serve => {
            Err(Error::ServeOnly.into())
        }
        McpCommand::Config { client } => setup::config(client),
    }
}

/// The `mcpServers` setting most clients read, for this executable; `None`
/// when the executable's path is unknown.
pub(crate) fn client_config() -> Option<String> {
    let executable = crate::agent_skill::executable()?;
    Some(setup::snippet(
        crate::cli::control::McpClient::ClaudeDesktop,
        &executable,
    ))
}

fn server_info() -> ServerInfo {
    ServerInfo {
        name: "sheprd".into(),
        title: Some("Sheprd".into()),
        version: crate::APP_VERSION.into(),
    }
}

/// Which switches are on now, as the app would read them on its first
/// frame. A config that cannot be read keeps them off.
fn switches() -> Switches {
    crate::config::Config::load_startup()
        .map(|config| Switches {
            mcp: config.features.mcp,
            machines: config.features.mcp && config.features.mcp_machines,
        })
        .unwrap_or_default()
}

/// This process's id, which owns the machines its client reserves: random,
/// so another `sheprd mcp` cannot guess it by accident.
fn session() -> &'static str {
    static SESSION: OnceLock<String> = OnceLock::new();
    SESSION.get_or_init(|| {
        let mut bytes = [0_u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos());
            return format!("{}-{nanos:x}", std::process::id());
        }
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    })
}

/// How this process's requests are marked, for `client`.
fn via(client: Option<String>) -> Via {
    Via::Mcp {
        client,
        session: Some(session().to_owned()),
    }
}

/// Lets go of every machine the client reserved and did not release, once
/// it disconnected, so none stays held for the idle 15 minutes.
fn release(
    machines: &RefCell<Machines>,
    mut run: impl FnMut(ControlCommand, &Context) -> crate::Result<Output>,
) {
    let claimed = machines.borrow_mut().take_claimed();
    crate::control::relay_as(Some(via(None)));
    for target in claimed {
        let release = crate::cli::control::MachineCommand::Release {
            name: target.name.clone(),
        };
        let command = ControlCommand::Machine(match target.host {
            Some(host) => crate::cli::control::MachineCommand::On {
                host,
                command: Box::new(release),
            },
            None => release,
        });
        let context = Context {
            json: true,
            window: None,
        };
        if let Err(error) = run(command, &context) {
            // Standard output belongs to the protocol.
            eprintln!("Could not release {}: {error}", target.name);
        }
    }
    crate::control::relay_as(None);
}

/// The tools, answered through `run` while `enabled` says the switch is on.
struct Sheprd<E, R> {
    enabled: E,
    run: R,
    /// Shared with [`serve`], which releases the machines afterwards.
    machines: Rc<RefCell<Machines>>,
}

impl<E, R> Sheprd<E, R> {
    fn new(enabled: E, run: R) -> Self {
        Self {
            enabled,
            run,
            machines: Rc::default(),
        }
    }
}

impl<E, R> Handler for Sheprd<E, R>
where
    E: FnMut() -> Switches,
    R: FnMut(ControlCommand, &Context) -> crate::Result<Output>,
{
    fn instructions(&mut self) -> Option<String> {
        Some(if (self.enabled)().mcp { ON } else { OFF }.into())
    }

    fn tools(&mut self) -> Vec<Tool> {
        let switches = (self.enabled)();
        if !switches.mcp {
            return Vec::new();
        }
        tools::offered(switches.machines)
            .map(tools::Spec::tool)
            .collect()
    }

    fn call(&mut self, call: Call) -> Result<ToolResult, UnknownTool> {
        let spec = tools::find(&call.name).ok_or(UnknownTool)?;
        let switches = (self.enabled)();
        let mut switch_off = if !switches.mcp {
            Some(Error::Off)
        } else if spec.needs_machines() && !switches.machines {
            Some(Error::MachinesOff)
        } else {
            None
        };
        if !(spec.name == "machine_release" && self.machines.borrow().has_claimed())
            && let Some(off) = switch_off.take()
        {
            return Ok(failure(&off.into()));
        }
        let mut arguments = Arguments::new(call.arguments);
        let parsed = arguments
            .number("window", 0..=u64::MAX)
            .and_then(|window| Ok((window, (spec.build)(&mut arguments)?)))
            .and_then(|parsed| arguments.finish().map(|()| parsed));
        let (window, mut command) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                let error = switch_off.unwrap_or(error);
                return Ok(failure(&error.into()));
            }
        };
        let is_on = switch_off.is_none();
        if let Some(off) = switch_off {
            let releasing_own = match &command {
                ControlCommand::Machine(crate::cli::control::MachineCommand::Release { name }) => {
                    self.machines.borrow().is_claimed(None, name)
                }
                ControlCommand::Machine(crate::cli::control::MachineCommand::On {
                    host,
                    command,
                }) => matches!(
                    command.as_ref(),
                    crate::cli::control::MachineCommand::Release { name }
                        if self.machines.borrow().is_claimed(Some(host), name)
                ),
                _ => false,
            };
            if !releasing_own {
                return Ok(failure(&off.into()));
            }
        }
        let context = Context { json: true, window };
        crate::control::relay_as(Some(via(call.client.map(|client| client.name))));
        // Resolve host aliases (ID vs case-insensitive label) to one stable
        // host ID before checking or recording scales and claims.
        if is_on
            && matches!(
                &command,
                ControlCommand::Machine(crate::cli::control::MachineCommand::On { .. })
            )
            && let Ok(hosts) = (self.run)(
                ControlCommand::Host(crate::cli::control::HostCommand::List),
                &context,
            )
        {
            let (_, data, failed) = hosts.parts();
            if !failed {
                self.machines.borrow_mut().update_hosts(data);
            }
        }
        // Removed when the call ends, whatever happened.
        let png = match picture::prepare(&mut command) {
            Ok(png) => png,
            Err(error) => return Ok(failure(&error.into())),
        };
        let kind = self.machines.borrow().prepare(&mut command);
        let screenshot = match &kind {
            machines::Kind::Screenshot(target) => Some(target.name.clone()),
            _ => None,
        };
        let result = match ((self.run)(command, &context), png.zip(screenshot)) {
            (Ok(output), Some(_)) if output.parts().2 => answer(&output),
            (Ok(_), Some((png, name))) => {
                picture::answer(&name, &png).unwrap_or_else(|error| failure(&error.into()))
            }
            (Ok(output), None) => answer(&output),
            (Err(error), _) => failure(&error),
        };
        self.machines.borrow_mut().record(kind, &result);
        Ok(result)
    }
}

/// An answer as text and, when the command gave an object, as data too.
fn answer(output: &Output) -> ToolResult {
    let (text, data, failed) = output.parts();
    let mut result = match data {
        serde_json::Value::Object(data) => ToolResult::structured(text, data.clone()),
        // Lists and messages travel as an object, so clients reading data
        // always get one.
        other => ToolResult::structured(
            text,
            serde_json::Map::from_iter([("result".into(), other.clone())]),
        ),
    };
    result.is_error = failed;
    result
}

/// A failure the model can act on: its code, as `--json` names it, and the
/// message the CLI prints.
fn failure(error: &crate::Error) -> ToolResult {
    let message = crate::notifications::safe_text(&error.to_string(), MAX_ERROR);
    let code = crate::control::error_code(error);
    let mut result = ToolResult::error(format!("{code}: {message}"));
    result.structured_content = Some(serde_json::Map::from_iter([(
        "error".into(),
        serde_json::json!({ "code": code, "message": message }),
    )]));
    result
}

#[cfg(test)]
mod tests;
