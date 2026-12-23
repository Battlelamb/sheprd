//! `sheprd <command> ...`: commands answered by the running app, or by
//! this process from the app's own files, without starting GPUI. Herdr's own
//! CLI already drives workspaces, tabs, panes, agents, and notifications;
//! these cover what only this client knows or draws.
mod app;
mod batch;
mod browser;
mod chat;
mod demo;
mod display;
mod exec;
mod fleet;
mod hosts;
mod library;
mod locks;
mod machine_agent;
#[cfg(feature = "mcp")]
mod mcp;
mod memory;
mod modal;
mod mods;
mod phone;
mod rail;
mod remote;
mod reviews;
mod secret;
mod settings;
mod share;
mod spaces;
mod suggest;
mod tabs;
mod traces;
mod work;

use super::CliError;
pub(crate) use super::args::Args;
pub use crate::control::{
    Cursor, EventKind, FontSize, MachineButton, MachineModifier, Script, Size, Sound, Switch,
    ZoomChange,
};
pub use app::{AppCommand, UiCommand, WindowCommand};
pub use batch::BatchCommand;
pub use browser::{BrowserCommand, Placement};
pub use chat::{BriefSource, ChatCommand, ChatPrCommand, ChatWatchCommand};
pub use demo::DemoCommand;
#[cfg(test)]
pub use demo::DemoResetOverrides;
pub use display::DisplayCommand;
pub use exec::ExecCommand;
pub use fleet::FleetCommand;
pub use hosts::{
    AutomationCommand, CloudCommand, HostCommand, PortsCommand, PrCommand, SecurityCommand,
};
pub use library::LibraryCommand;
pub use locks::{LockCommand, LockHookCommand, LockHooksCommand};
#[cfg(feature = "mcp")]
pub(crate) use machine_agent::combination as key_combination;
#[cfg(feature = "mcp")]
pub use mcp::{McpClient, McpCommand};
pub use memory::{MemoryAdd, MemoryCommand};
pub use modal::ModalCommand;
pub use mods::ModCommand;
pub use phone::{PhoneCommand, PhoneTarget};
pub use rail::{ChatRailCommand, ChatRailRun, PanelSource, RailTarget};
pub use remote::RemoteCommand;
pub use reviews::ReviewServiceCommand;
pub use settings::{
    CaffeineCommand, ConfigCommand, IntegrationsCommand, KeybindsCommand, LanguageCommand,
    SoundCommand, ThemeCommand, UpdateCommand,
};
pub use share::ShareCommand;
pub use spaces::SpaceCommand;
use std::ffi::OsString;
pub use suggest::SuggestCommand;
pub use tabs::{CodeCommand, FileAt, Items, MachineCommand, OrchestratorCommand, TabCommand};
pub use traces::TracesCommand;
pub use work::{
    CheckpointCommand, FanOut, NotesCommand, ProgressCommand, WaitFor, WorktreeCommand,
};

/// What to do, and how the answer is printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub command: ControlCommand,
    /// Print the answer as one JSON document instead of text.
    pub json: bool,
    /// The window to act in, by the ID `window list` prints. Absent, the
    /// window showing the caller's workspace (none: refused), or outside
    /// Herdr the frontmost one.
    pub window: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlCommand {
    /// Usage for every command, or for one family.
    Help(Option<&'static str>),
    Status,
    Skill,
    Browser(BrowserCommand),
    App(AppCommand),
    /// Open a folder as the palette's Open Project does.
    Open {
        path: std::path::PathBuf,
    },
    Window(WindowCommand),
    Ui(UiCommand),
    Tab(TabCommand),
    Code(CodeCommand),
    Devices,
    Display(DisplayCommand),
    Machine(MachineCommand),
    Orchestrator(OrchestratorCommand),
    Review,
    Chat(ChatCommand),
    Px0,
    Labels(sheprd_remote_control::control::labels::Command),
    /// Path-scoped tab file locks and managed agent lock hooks.
    Lock(LockCommand),
    Notes(NotesCommand),
    Library(LibraryCommand),
    Memory(MemoryCommand),
    /// Indexed agent session traces and worktree file-edit attribution.
    Traces(TracesCommand),
    Demo(DemoCommand),
    /// `sheprd notifications [status]`: the daemon that posts while Sheprd
    /// is closed.
    Notifications,
    /// `sheprd mcp`: an MCP server on stdio, or a client's configuration.
    #[cfg(feature = "mcp")]
    Mcp(McpCommand),
    Worktree(WorktreeCommand),
    /// Closed spaces the sidebar keeps: list or forget them.
    Space(SpaceCommand),
    /// Progress shown on the caller's space in the sidebar.
    Progress(ProgressCommand),
    /// Every kind of note the user sent this pane: page, review, terminal.
    Feedback {
        wait: u64,
    },
    Checkpoint(CheckpointCommand),
    /// List the scripts, or run one.
    Scripts {
        kind: Option<Script>,
    },
    Teleport {
        worktree: Option<String>,
        host: String,
    },
    FanOut(FanOut),
    Pr(PrCommand),
    Host(HostCommand),
    Cloud(CloudCommand),
    Ports(PortsCommand),
    Processes {
        pane: Option<String>,
        /// A herdr-core terminal, by its address such as `t7`.
        terminal: Option<String>,
    },
    Usage,
    /// The agent a new chat would start with by plan usage.
    UsagePick,
    System,
    /// Every host's CPU and memory over a range, and when to replace it.
    Capacity {
        range: Option<crate::control::protocol::hosts::CapacityRange>,
    },
    Security(SecurityCommand),
    Automation(AutomationCommand),
    Remote(RemoteCommand),
    /// The fleet: what the daemon keeps, and Settings > Fleet's questions.
    Fleet(FleetCommand),
    Secret(crate::control::protocol::secret::SecretOp),
    /// The mods the window runs; `check` runs here.
    Mod(ModCommand),
    /// Review services; `check` runs here.
    ReviewService(ReviewServiceCommand),
    /// Persistent window/global modals, secret vault, progress pill, runbooks, and cues.
    Modal(ModalCommand),
    /// Agents driving a paired phone's app.
    Phone(PhoneCommand),
    /// Share-sheet catalog and worktree/ACP dispatch.
    Share(ShareCommand),
    Search {
        files: bool,
        query: String,
        limit: usize,
    },
    Config(ConfigCommand),
    Theme(ThemeCommand),
    Font(ThemeCommand),
    Language(LanguageCommand),
    Keybinds(KeybindsCommand),
    Caffeine(CaffeineCommand),
    Sound(SoundCommand),
    Bell,
    Events {
        after: Option<Cursor>,
        follow: bool,
        wait: u64,
        kinds: Vec<EventKind>,
    },
    Wait {
        what: WaitFor,
        timeout: u64,
    },
    /// Run a command by its `[keybindings]` name, as the palette does.
    Run {
        name: String,
    },
    Commands,
    Logs {
        path: bool,
        lines: usize,
    },
    Update(UpdateCommand),
    Diagnostics {
        output: std::path::PathBuf,
    },
    Integrations(IntegrationsCommand),
    /// What the app suggests doing next, outside any prompt.
    Suggest(SuggestCommand),
}

/// The words that start a control command, with a one-line summary each,
/// for the top-level help.
pub const FAMILIES: &[(&str, &str)] = &[
    (
        "status",
        "Whether Sheprd runs, its version, windows, and hosts",
    ),
    ("skill", "Print the agent skill describing these commands"),
    (
        "browser",
        "Browser tabs: open, reload, list, navigate, page notes",
    ),
    ("app", "Bring the app forward, hide it, or quit it"),
    (
        "open",
        "Open a folder in Sheprd, starting the app if needed",
    ),
    (
        "window",
        "List, open, focus, resize, detach, or reconnect windows",
    ),
    ("ui", "Sidebar, status bar, and terminal font size"),
    ("tab", "List, focus, or close the app's own tabs"),
    (
        "code",
        "Show a file in a code tab or open it in your editor",
    ),
    ("devices", "Open the Devices overview"),
    (
        "display",
        "Stream or capture remote host displays and ADB Android devices",
    ),
    (
        "machine",
        "Virtual machines: show, list, set up, suspend, or delete one",
    ),
    (
        "orchestrator",
        "A repository's issues, pull requests, and runs",
    ),
    ("review", "Open the review of the uncommitted changes"),
    (
        "chat",
        "Native views of herdr-acp chats: start one, list them, show or hide one",
    ),
    ("px0", "Open px0 on the caller's local checkout"),
    (
        "labels",
        "Manage agent and worktree tags shown on paired phones",
    ),
    (
        "lock",
        "Path-scoped file locks across tabs sharing a checkout",
    ),
    ("notes", "Notes kept on worktrees"),
    (
        "library",
        "Pictures, pages, files, and links sent in every chat",
    ),
    (
        "memory",
        "What agents learned about a repository, shared by its worktrees",
    ),
    (
        "traces",
        "Indexed agent session traces and which agents edited files in this worktree",
    ),
    (
        "demo",
        "A demo of made-up projects and agents: start, stop, status, journal",
    ),
    #[cfg(feature = "mcp")]
    (
        "mcp",
        "Serve Sheprd's tools to MCP clients, or print a client's setup",
    ),
    (
        "worktree",
        "List app-kept worktrees, open their dialogs, or mute notifications",
    ),
    (
        "space",
        "Create a space on your last- or most-used backend, list or close other spaces, or manage closed ones",
    ),
    (
        "progress",
        "Show how far your work has come on your space in the sidebar",
    ),
    (
        "feedback",
        "Notes the user sent this pane, from pages, reviews, or terminals",
    ),
    (
        "checkpoint",
        "Worktree history (list --json includes chat turn links), create, diff, restore",
    ),
    (
        "scripts",
        "A repository's worktree setup, run, and archive scripts",
    ),
    ("teleport", "Move a worktree to another host"),
    (
        "fan-out",
        "Send one prompt to several agents, each in its own worktree",
    ),
    ("pr", "The pull request of the caller's branch"),
    ("host", "List the window's hosts, show one, or mute one"),
    (
        "cloud",
        "Saved cloud machines: list, add, run a command, destroy",
    ),
    (
        "ports",
        "Listening ports, and forwarding them to this machine",
    ),
    ("processes", "The processes running under a pane"),
    (
        "notifications",
        "Whether system notifications post while Sheprd is closed",
    ),
    ("usage", "AI plan usage on the selected host"),
    ("system", "The selected host's load"),
    (
        "capacity",
        "Each host's CPU and memory over days, and when to replace it",
    ),
    (
        "security",
        "Vulnerability reports and Dependabot alerts of your repositories",
    ),
    (
        "automation",
        "Open an automation script's approval in Sheprd; the user approves",
    ),
    (
        "remote",
        "Remote control from a phone: status, pairing, and paired devices",
    ),
    (
        "secret",
        "List held secrets, inspect vault metadata and audit history, or open Settings",
    ),
    (
        "fleet",
        "Your computers and phones as one fleet: members, hosts, removing",
    ),
    (
        "phone",
        "Show the person a screen or a note in the phone app, or read its screen",
    ),
    (
        "share",
        "Share-sheet catalog and worktree/ACP agent dispatch with screenshots",
    ),
    (
        "mod",
        "Mods: list, reload, read logs, or check a mod folder",
    ),
    (
        "review-service",
        "Review services: list them, or check a server works with Sheprd",
    ),
    (
        "suggest",
        "Suggestions of what to do next: list, add, dismiss, show",
    ),
    (
        "modal",
        "Persistent window/global modals, secret vault, progress pill, runbooks, and cues",
    ),
    ("search", "Find a symbol or a file in the focused checkout"),
    (
        "config",
        "Sheprd settings: path, list, search, get, set, unset, reload, check",
    ),
    ("theme", "List or choose a color theme"),
    ("font", "List or choose the terminal font"),
    ("language", "The language Sheprd shows, or choose one"),
    ("keybinds", "List shortcuts and check them for conflicts"),
    ("caffeine", "Keep the machine awake"),
    ("sound", "List or play notification sounds"),
    ("bell", "Ring the terminal bell"),
    ("events", "What happened in the app, as a stream"),
    ("wait", "Wait for feedback, a window, or a tab to close"),
    (
        "run",
        "Run any app command by name, as the command palette does",
    ),
    ("commands", "List the commands `run` accepts"),
    ("logs", "Print or locate the app's log"),
    (
        "update",
        "Check for an app update, or show the install dialog",
    ),
    ("diagnostics", "Write a redacted bundle for a bug report"),
    ("integrations", "Agent integrations and the agent skill"),
];

/// Whether `args` are a control command asking for JSON, whose errors,
/// usage errors included, are then printed as JSON.
pub fn wants_json(args: &[OsString]) -> bool {
    args.first().is_some_and(is_family)
        && args
            .iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "--json")
}

pub fn is_family(word: &OsString) -> bool {
    FAMILIES.iter().any(|(name, _)| word == *name)
}

/// The longest wait any command accepts, in seconds.
pub const MAX_WAIT: u64 = 600;

fn switch(word: Option<OsString>) -> Result<Switch, CliError> {
    match word.as_ref().and_then(|word| word.to_str()) {
        None => Ok(Switch::Toggle),
        Some("on" | "show") => Ok(Switch::On),
        Some("off" | "hide") => Ok(Switch::Off),
        Some("toggle") => Ok(Switch::Toggle),
        Some(_) => Err(CliError::InvalidValue("on|off|toggle")),
    }
}

fn wait_option(args: &mut Args, flag: &'static str) -> Result<u64, CliError> {
    Ok(args.number(flag, 0..=MAX_WAIT)?.unwrap_or(0))
}

/// A verb that names no subcommand of `family`.
fn unknown(family: &'static str, verb: OsString) -> CliError {
    CliError::UnknownCommand {
        family,
        command: verb,
    }
}

/// Parses everything after the family word. `--json`, `--window ID`, and
/// `--help` may appear anywhere.
pub fn parse(
    family: OsString,
    rest: impl Iterator<Item = OsString>,
) -> Result<Invocation, CliError> {
    let family = FAMILIES
        .iter()
        .map(|(name, _)| *name)
        .find(|name| family == *name)
        .ok_or(CliError::UnknownOption(family))?;
    let mut args = Args::new(rest, family);
    // Browser help stays as it was: any `--help` prints the browser usage.
    if family == "browser" {
        let json = args.flag("--json");
        let window = args.number("--window", 0..=u64::MAX)?;
        return Ok(Invocation {
            command: ControlCommand::Browser(browser::parse(&mut args)?),
            json,
            window,
        });
    }
    if args.wants_help() {
        return Ok(Invocation {
            command: ControlCommand::Help(Some(family)),
            json: false,
            window: None,
        });
    }
    let json = args.flag("--json");
    let window = args.number("--window", 0..=u64::MAX)?;
    let command = command(family, &mut args)?;
    args.finish()?;
    Ok(Invocation {
        command,
        json,
        window,
    })
}

fn command(family: &'static str, args: &mut Args) -> Result<ControlCommand, CliError> {
    Ok(match family {
        "status" => ControlCommand::Status,
        "skill" => ControlCommand::Skill,
        "app" => ControlCommand::App(app::app(args)?),
        "open" => ControlCommand::Open {
            path: args.required("DIR")?.into(),
        },
        "window" => ControlCommand::Window(app::window(args)?),
        "ui" => ControlCommand::Ui(app::ui(args)?),
        "tab" => ControlCommand::Tab(tabs::tab(args)?),
        "code" => ControlCommand::Code(tabs::code(args)?),
        "devices" => {
            tabs::open_only(args)?;
            ControlCommand::Devices
        }
        "machine" => ControlCommand::Machine(tabs::machine(args)?),
        "orchestrator" => ControlCommand::Orchestrator(tabs::orchestrator(args)?),
        "review" => {
            tabs::open_only(args)?;
            ControlCommand::Review
        }
        "chat" => ControlCommand::Chat(chat::chat(args)?),
        "px0" => {
            tabs::open_only(args)?;
            ControlCommand::Px0
        }
        "labels" => ControlCommand::Labels(
            sheprd_remote_control::control::labels::Command::parse(args.take_all()).map_err(
                |_| CliError::InvalidValue(sheprd_remote_control::control::labels::USAGE),
            )?,
        ),
        "lock" => ControlCommand::Lock(locks::command(args)?),
        "notes" => ControlCommand::Notes(work::notes(args)?),
        "library" => ControlCommand::Library(library::library(args)?),
        "memory" => ControlCommand::Memory(memory::memory(args)?),
        "traces" => ControlCommand::Traces(traces::command(args)?),
        "demo" => ControlCommand::Demo(demo::demo(args)?),
        "display" => ControlCommand::Display(display::display(args)?),
        #[cfg(feature = "mcp")]
        "mcp" => ControlCommand::Mcp(mcp::mcp(args)?),
        "worktree" => ControlCommand::Worktree(work::worktree(args)?),
        "space" => ControlCommand::Space(spaces::space(args)?),
        "progress" => ControlCommand::Progress(work::progress(args)?),
        "feedback" => ControlCommand::Feedback {
            wait: wait_option(args, "--wait")?,
        },
        "checkpoint" => ControlCommand::Checkpoint(work::checkpoint(args)?),
        "scripts" => ControlCommand::Scripts {
            kind: work::script_kind(args)?,
        },
        "teleport" => ControlCommand::Teleport {
            host: args
                .text_option("--to")?
                .ok_or(CliError::MissingValue("--to"))?,
            worktree: args.optional_text()?,
        },
        "fan-out" => ControlCommand::FanOut(work::fan_out(args)?),
        "pr" => ControlCommand::Pr(hosts::pr(args)?),
        "host" => ControlCommand::Host(hosts::host(args)?),
        "cloud" => ControlCommand::Cloud(hosts::cloud(args)?),
        "ports" => ControlCommand::Ports(hosts::ports(args)?),
        "notifications" => match args.verb() {
            None => ControlCommand::Notifications,
            Some(verb) if verb == "status" => ControlCommand::Notifications,
            Some(verb) => return Err(unknown("notifications", verb)),
        },
        "processes" => ControlCommand::Processes {
            pane: args.text_option("--pane")?,
            terminal: args.text_option("--terminal")?,
        },
        "usage" => match args.verb() {
            None => ControlCommand::Usage,
            Some(verb) if verb == "pick" => ControlCommand::UsagePick,
            Some(_) => return Err(CliError::InvalidValue("pick")),
        },
        "system" => ControlCommand::System,
        "capacity" => ControlCommand::Capacity {
            range: args
                .text_option("--range")?
                .map(|text| {
                    crate::control::protocol::hosts::CapacityRange::parse(&text)
                        .ok_or(CliError::InvalidValue("24h|7d|30d|90d"))
                })
                .transpose()?,
        },
        "security" => ControlCommand::Security(hosts::security(args)?),
        "automation" => ControlCommand::Automation(hosts::automation(args)?),
        "remote" => ControlCommand::Remote(remote::remote(args)?),
        "fleet" => ControlCommand::Fleet(fleet::fleet(args)?),
        "secret" => ControlCommand::Secret(secret::parse(args)?),
        "phone" => ControlCommand::Phone(phone::phone(args)?),
        "share" => ControlCommand::Share(share::share(args)?),
        "mod" => ControlCommand::Mod(mods::command(args)?),
        "review-service" => ControlCommand::ReviewService(reviews::command(args)?),
        "suggest" => ControlCommand::Suggest(suggest::command(args)?),
        "modal" => ControlCommand::Modal(modal::command(args)?),
        "search" => {
            let files = match args.verb().as_ref().and_then(|verb| verb.to_str()) {
                Some("symbol" | "symbols") => false,
                Some("file" | "files") => true,
                _ => return Err(CliError::InvalidValue("symbol|file")),
            };
            ControlCommand::Search {
                limit: args.number("--limit", 1..=200)?.unwrap_or(20),
                query: args.words()?.ok_or(CliError::MissingArgument {
                    command: "search",
                    what: "QUERY",
                })?,
                files,
            }
        }
        "config" => ControlCommand::Config(settings::config(args)?),
        "theme" => ControlCommand::Theme(settings::theme(args)?),
        "font" => ControlCommand::Font(settings::theme(args)?),
        "language" => ControlCommand::Language(settings::language(args)?),
        "keybinds" => ControlCommand::Keybinds(settings::keybinds(args)?),
        "caffeine" => ControlCommand::Caffeine(settings::caffeine(args)?),
        "sound" => ControlCommand::Sound(settings::sound(args)?),
        "bell" => ControlCommand::Bell,
        "events" => {
            let kinds = args
                .options("--kind")?
                .iter()
                .map(|kind| {
                    kind.to_str()
                        .and_then(|kind| kind.parse().ok())
                        .ok_or(CliError::InvalidValue("--kind"))
                })
                .collect::<Result<_, _>>()?;
            ControlCommand::Events {
                follow: args.flag("--follow"),
                after: args
                    .text_option("--after")?
                    .map(|after| {
                        after
                            .parse()
                            .map_err(|()| CliError::InvalidValue("--after"))
                    })
                    .transpose()?,
                wait: wait_option(args, "--wait")?,
                kinds,
            }
        }
        "wait" => ControlCommand::Wait {
            timeout: args.number("--timeout", 1..=MAX_WAIT)?.unwrap_or(60),
            what: work::wait_for(args)?,
        },
        "run" => ControlCommand::Run {
            name: args.required_text("COMMAND")?,
        },
        "commands" => ControlCommand::Commands,
        "logs" => ControlCommand::Logs {
            path: args.flag("--path"),
            lines: args
                .number("--lines", 1..=crate::diagnostics::TAIL_RECORDS)?
                .unwrap_or(100),
        },
        "update" => ControlCommand::Update(settings::update(args)?),
        "diagnostics" => {
            match args.verb().as_ref().and_then(|verb| verb.to_str()) {
                Some("bundle") => {}
                _ => return Err(CliError::InvalidValue("bundle")),
            }
            ControlCommand::Diagnostics {
                output: args.required("PATH")?.into(),
            }
        }
        "integrations" => ControlCommand::Integrations(settings::integrations(args)?),
        _ => return Err(CliError::UnknownOption(family.into())),
    })
}

/// `--for 90m`: seconds, minutes, or hours.
fn duration(text: &str) -> Option<u64> {
    let (number, unit) = text.split_at(text.find(|c: char| !c.is_ascii_digit())?);
    let number: u64 = number.parse().ok()?;
    let seconds = match unit {
        "s" => number,
        "m" => number.checked_mul(60)?,
        "h" => number.checked_mul(3600)?,
        _ => return None,
    };
    (seconds > 0).then_some(seconds)
}
