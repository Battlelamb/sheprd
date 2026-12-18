//! Command-line parsing, pure and on OS strings so paths need not be UTF-8.

use std::{
    ffi::{OsStr, OsString},
    num::{NonZeroU32, NonZeroU64},
    path::PathBuf,
};

use crate::{agents::Agent, mirror::transcript::TranscriptAgent};

pub(crate) use help::HELP;

mod client;
mod daemon;
mod display;
mod help;
mod library;
mod pty;
mod session_helpers;
mod traces;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("name an agent ({}) or give a command after `--`", Agent::names())]
    MissingAgent,
    #[error("unknown agent `{0}`; known agents are {names}", names = Agent::names())]
    UnknownAgent(String),
    #[error("unknown option `{}`", .0.to_string_lossy())]
    UnknownOption(OsString),
    #[error("`{0}` needs a value")]
    MissingValue(&'static str),
    #[error("`{0}` must be valid UTF-8")]
    NotUtf8(&'static str),
    #[error("give the agent command after `--`")]
    EmptyCommand,
    #[error("this command needs a chat's endpoint id")]
    MissingEndpoint,
    #[error("`{0}` is not a chat endpoint id")]
    InvalidEndpoint(String),
    #[error("mirror and observe support only codex and claude transcripts")]
    TranscriptAgent,
    #[error("observe needs a Codex/Claude session UUID, positive PID and process start ticks")]
    ObserveIdentity,
    #[error("`--choose` starts a built-in agent, not a custom command")]
    ChooseCommand,
    #[error("`{0}` is not a thread id")]
    InvalidThread(String),
    #[error("usage: sheprd-acp rewind THREAD PROMPT_ENTRY [--files] [--apply]")]
    Rewind,
    #[error("--continuation needs a fresh built-in chat without a brief or adapter")]
    Continuation,
    #[error("`--thread` continues a built-in agent's session named by `--load` or `--resume`")]
    ThreadWithoutLoad,
    #[error("terminal must be a nonempty local identifier without routing or whitespace")]
    InvalidTerminal,
    #[error("unknown session agent `{0}`")]
    SessionAgent(String),
    #[error(transparent)]
    T3Mode(#[from] sheprd_t3::launch::UnknownMode),
    #[error("`--branch` needs `--base`")]
    BranchWithoutBase,
    #[error("`--mcp-server` takes an ACP McpServerStdio as JSON: {0}")]
    InvalidMcpServer(String),
    #[error("`--mcp-server` names `{0}` twice")]
    DuplicateMcpServer(String),
    #[error(
        "unknown steer-pop format `{0}`; expected {names}",
        names = crate::steer_hook::Format::NAMES
    )]
    InvalidSteerFormat(String),
    #[error(
        "unknown steer-install agent `{0}`; expected {names}",
        names = crate::steer_hook::Target::NAMES
    )]
    InvalidSteerTarget(String),
    #[error("`{0}` is not a valid bot slug")]
    InvalidBotSlug(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Parsed {
    Run(Options),
    #[cfg(feature = "integration-test")]
    Mockup {
        file: PathBuf,
        headless: bool,
    },
    #[cfg(feature = "integration-test")]
    MockupServe(PathBuf),
    /// Carry a client connection to a running chat over stdin and stdout.
    Connect(sheprd_chat_protocol::EndpointId),
    /// Carry many client connections to this host's chats over stdin and
    /// stdout at once.
    Multiplex,
    /// Continue the exact chat belonging to this kept core terminal.
    Restore(sheprd_chat_protocol::EndpointId),
    Rewind(crate::rewind::Command),
    Turns(sheprd_chat_protocol::thread::ThreadId),
    /// Watch an existing CLI transcript without starting or driving an agent.
    Mirror(MirrorOptions),
    /// Project one verified running CLI process over standard streams.
    Observe(ObserveOptions),
    /// Follow and steer a T3 Code thread, without starting any agent.
    T3(T3Options),
    /// Run or manage the native `sheprd-acp` session daemon.
    Daemon(crate::daemon::Command),
    /// Interactive terminal/SSH client or scriptable daemon CLI command.
    Client(crate::terminal_ux::ClientCommand),
    /// List or stream this host's desktop displays and attached ADB Android devices.
    Display(crate::display::Command),
    /// List the agents installed here, one name per line or as JSON with
    /// cached models, modes, and picks.
    Agents {
        json: bool,
    },
    Budget {
        thread: sheprd_chat_protocol::thread::ThreadId,
        json: bool,
    },
    Pod {
        request: crate::pod::Request,
        json: bool,
    },
    Session(crate::session_helpers::Command),
    /// What this host's chats sent, for the computers that read it.
    Library(crate::library::Command),
    /// This host's index of agent sessions.
    Traces(crate::traces::Command),
    /// Serve a thread's transcript file to its agent over MCP on stdio.
    ThreadMcp(sheprd_chat_protocol::thread::ThreadId),
    /// Serve right-sidebar panel tools for a chat endpoint over MCP on stdio.
    RailMcp(sheprd_chat_protocol::EndpointId),
    /// Serve coordinator-bot tools over MCP on stdio.
    BotMcp(crate::bot_mcp::Options),
    /// Print a coordinator bot's system preamble to stdout.
    BotPreamble(crate::bot_mcp::PreambleOptions),
    Gateway(String),
    /// Pop any pending hook-steered prompts from the active chat endpoint.
    SteerPop(crate::steer_hook::PopOptions),
    /// Install or remove this host's hook-based steering integration.
    SteerInstall(crate::steer_hook::InstallOptions),
    /// Detached native PTY holder serving one shell over `private_endpoint`.
    PtyHolder(crate::pty::HolderOptions),
    /// Internal Unix session-leader exec shim for `pty-holder`.
    PtyExec {
        program: OsString,
        args: Vec<OsString>,
    },
    Help,
    Version,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Options {
    /// Reach a built-in agent through its ACP adapter even where `herdr-acp`
    /// can speak to the agent itself.
    pub adapter: bool,
    pub agent: AgentChoice,
    /// Listen for Sheprd and other clients.
    pub attach: bool,
    /// A file holding the first prompt, another agent's brief, which this
    /// program reads, removes, and sends once the session opens.
    pub brief_file: Option<PathBuf>,
    pub muted_brief: bool,
    /// The agent that wrote the brief.
    pub brief_from: Option<Agent>,
    /// Let a client switch to another installed agent until the first
    /// prompt reaches this one.
    pub choose: bool,
    pub continuation: Option<sheprd_chat_protocol::thread::ThreadId>,
    pub cwd: Option<PathBuf>,
    /// A file holding a search that found nothing and what its client
    /// knows, which this program reads, removes, and looks with; the chat
    /// is temporary.
    pub find_file: Option<PathBuf>,
    /// Run without the in-pane chat view.
    pub headless: bool,
    /// The agent's session to continue instead of starting a new one.
    pub load: Option<String>,
    /// Stdio MCP servers given to the agent besides the chat's own.
    pub mcp_servers: Vec<crate::mcp::Server>,
    /// The display name for a custom command.
    pub name: Option<String>,
    /// The pi-family program a Pi chat starts, overriding its environment
    /// when set; a restore sets it from the record of the chat it continues.
    pub pi_program: Option<sheprd_chat_protocol::PiProgram>,
    /// Stop rather than start a new session when the agent cannot continue
    /// `load`, as `--resume` asks.
    pub require_load: bool,
    /// The thread the continued session belongs to, kept on as that thread
    /// rather than a new one.
    pub thread: Option<sheprd_chat_protocol::thread::ThreadId>,
}

impl Options {
    pub(crate) fn command(program: OsString, args: Vec<OsString>) -> Self {
        Self {
            adapter: false,
            agent: AgentChoice::Command { program, args },
            attach: true,
            brief_file: None,
            muted_brief: false,
            brief_from: None,
            choose: false,
            continuation: None,
            cwd: None,
            find_file: None,
            headless: false,
            load: None,
            mcp_servers: Vec::new(),
            name: None,
            pi_program: None,
            require_load: false,
            thread: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AgentChoice {
    Builtin {
        agent: Agent,
        args: Vec<OsString>,
    },
    Command {
        program: OsString,
        args: Vec<OsString>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MirrorOptions {
    pub agent: TranscriptAgent,
    pub endpoint: Option<sheprd_chat_protocol::EndpointId>,
    pub pane: Option<String>,
    pub path: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct T3Options {
    pub endpoint: Option<sheprd_chat_protocol::EndpointId>,
    pub pane: Option<String>,
    /// The server's address; by default the one running on this computer.
    pub server: Option<String>,
    pub thread: T3Thread,
    /// The access token `sheprd-t3 pair` kept.
    pub token_file: PathBuf,
}

/// The thread `sheprd-acp t3` follows.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum T3Thread {
    /// One that exists, by id.
    Existing(String),
    /// One it starts first.
    New(sheprd_t3::launch::Request),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ObserveOptions {
    pub agent: TranscriptAgent,
    pub pane: Option<String>,
    pub pid: u32,
    pub session: String,
    /// The process's start time in clock ticks, which a reused PID lacks.
    pub started: u64,
}

pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Parsed, Error> {
    let mut args = args.into_iter().peekable();
    // A subcommand word is consumed before its own arguments are parsed.
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("session-report" | "session-discover" | "session-convert" | "session-install") => {
            return session_helpers::parse(args);
        }
        #[cfg(feature = "integration-test")]
        Some("mockup" | "mockup-serve") => {
            let serve = args.next().is_some_and(|arg| arg == "mockup-serve");
            let headless = !serve && args.next_if(|arg| arg == "--headless").is_some();
            let file = args.next().ok_or(Error::MissingValue("mockup FILE"))?;
            if file == "--help" || file == "-h" {
                return Ok(Parsed::Help);
            }
            if let Some(extra) = args.next() {
                return Err(Error::UnknownOption(extra));
            }
            return Ok(if serve {
                Parsed::MockupServe(file.into())
            } else {
                Parsed::Mockup {
                    file: file.into(),
                    headless,
                }
            });
        }
        Some("daemon") => {
            args.next();
            return daemon::parse(args);
        }
        Some("a" | "attach") => {
            args.next();
            return client::parse_attach(args);
        }
        Some("ls") => {
            args.next();
            return client::parse_ls(args);
        }
        Some("new") => {
            args.next();
            return client::parse_new(args);
        }
        Some("capture") => {
            args.next();
            return client::parse_capture(args);
        }
        Some("send") => {
            args.next();
            return client::parse_send(args);
        }
        Some("wait") => {
            args.next();
            return client::parse_wait(args);
        }
        Some("kill") => {
            args.next();
            return client::parse_kill(args);
        }
        Some("pin") => {
            args.next();
            return client::parse_pin(args);
        }
        Some("ssh") => {
            args.next();
            return client::parse_ssh(args);
        }
        Some("display") => {
            args.next();
            return display::parse(args);
        }
        Some("agents") => {
            args.next();
            let mut json = false;
            for arg in args {
                match arg.to_str() {
                    Some("--json") => json = true,
                    Some("-h" | "--help") => return Ok(Parsed::Help),
                    _ => return Err(Error::UnknownOption(arg)),
                }
            }
            return Ok(Parsed::Agents { json });
        }
        Some("multiplex") => {
            args.next();
            return match args.next() {
                Some(extra) => Err(Error::UnknownOption(extra)),
                None => Ok(Parsed::Multiplex),
            };
        }
        Some("turns") => {
            args.next();
            let id = utf8(args.next(), "turns THREAD")?;
            if matches!(id.as_str(), "-h" | "--help") {
                return Ok(Parsed::Help);
            }
            if let Some(extra) = args.next() {
                return Err(Error::UnknownOption(extra));
            }
            return Ok(Parsed::Turns(
                id.parse().map_err(|_| Error::InvalidThread(id))?,
            ));
        }
        Some("rewind") => {
            args.next();
            return crate::rewind::parse(args);
        }
        Some("connect" | "restore") => {
            let restoring = args.next().is_some_and(|arg| arg == "restore");
            let id = utf8(args.next(), "connect").map_err(|_| Error::MissingEndpoint)?;
            if let Some(extra) = args.next() {
                return Err(Error::UnknownOption(extra));
            }
            return id
                .parse()
                .map(|id| {
                    if restoring {
                        Parsed::Restore(id)
                    } else {
                        Parsed::Connect(id)
                    }
                })
                .map_err(|_| Error::InvalidEndpoint(id));
        }
        Some("t3") => {
            args.next();
            return t3(args);
        }
        Some("mirror") => {
            args.next();
            return mirror(args);
        }
        Some("library") => {
            args.next();
            return library::parse(args);
        }
        Some("budget") => {
            args.next();
            let Some(mut args) = unless_help(args) else {
                return Ok(Parsed::Help);
            };
            let id = utf8(args.next(), "budget THREAD")?;
            let json = args.as_slice().first().is_some_and(|arg| arg == "--json");
            if json {
                args.next();
            }
            if let Some(extra) = args.next() {
                return Err(Error::UnknownOption(extra));
            }
            return Ok(Parsed::Budget {
                thread: id.parse().map_err(|_| Error::InvalidThread(id))?,
                json,
            });
        }
        Some("pod") => {
            args.next();
            let Some(args) = unless_help(args) else {
                return Ok(Parsed::Help);
            };
            let mut words = Vec::new();
            let mut json = false;
            for word in args {
                if word == "--json" {
                    json = true;
                } else {
                    words.push(utf8(Some(word), "pod")?);
                }
            }
            let request = match words.as_slice() {
                [] => crate::pod::Request::Status,
                [word] if word == "status" => crate::pod::Request::Status,
                [word] if word == "groups" => crate::pod::Request::Groups,
                [word] if word == "exchange" && !json => crate::pod::Request::Exchange,
                [word] if word == "staged" => crate::pod::Request::Staged,
                [plan] if plan == "plan" => return Err(Error::MissingValue("pod plan PATH")),
                [plan, path, ..] if plan == "plan" && words.len() <= 3 => {
                    crate::pod::Request::Plan {
                        path: path.clone(),
                        symbol: words.get(2).cloned(),
                    }
                }
                _ => return Err(Error::UnknownOption(words.join(" ").into())),
            };
            return Ok(Parsed::Pod { request, json });
        }
        Some("traces") => {
            args.next();
            return traces::parse(args);
        }
        Some(crate::thread_mcp::COMMAND) => {
            args.next();
            return crate::thread_mcp::parse(args).map(Parsed::ThreadMcp);
        }
        Some("mcp-gateway") => {
            args.next();
            let agent = match args.next() {
                Some(a) if a == "--help" || a == "-h" => return Ok(Parsed::Help),
                Some(a) if a.to_str().is_some_and(sheprd_mcp::gateway::valid_name) => {
                    a.to_string_lossy().into_owned()
                }
                Some(a) => return Err(Error::UnknownOption(a)),
                None => "external".into(),
            };
            if let Some(extra) = args.next() {
                return Err(Error::UnknownOption(extra));
            }
            return Ok(Parsed::Gateway(agent));
        }
        Some(crate::rail_mcp::COMMAND) => {
            args.next();
            return crate::rail_mcp::parse(args).map(Parsed::RailMcp);
        }
        Some(crate::bot_mcp::COMMAND) => {
            args.next();
            return crate::bot_mcp::parse(args);
        }
        Some(crate::bot_mcp::PREAMBLE_COMMAND) => {
            args.next();
            return crate::bot_mcp::parse_preamble(args);
        }
        Some(crate::steer_hook::POP_COMMAND) => {
            args.next();
            return crate::steer_hook::parse_pop(args);
        }
        Some(crate::steer_hook::INSTALL_COMMAND) => {
            args.next();
            return crate::steer_hook::parse_install(args);
        }
        Some("observe") => {
            args.next();
            return observe(args);
        }
        Some(crate::pty::HOLDER_SUBCOMMAND) => {
            args.next();
            return pty::parse_holder(args);
        }
        Some(crate::pty::EXEC_SUBCOMMAND) => {
            args.next();
            return pty::parse_exec(args);
        }
        _ => {}
    }
    let mut options = Options::command(OsString::new(), Vec::new());
    let mut agent = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Parsed::Help),
            Some("-V" | "--version") => return Ok(Parsed::Version),
            Some("--acp") => options.adapter = true,
            Some("--choose") => options.choose = true,
            Some("--headless") => options.headless = true,
            Some("--no-attach") => options.attach = false,
            Some("--cwd") => {
                options.cwd = Some(args.next().ok_or(Error::MissingValue("--cwd"))?.into());
            }
            Some("--load") => options.load = Some(utf8(args.next(), "--load")?),
            Some("--resume") => {
                options.load = Some(utf8(args.next(), "--resume")?);
                options.require_load = true;
            }
            Some("--name") => options.name = Some(utf8(args.next(), "--name")?),
            Some("--mcp-server") => {
                let server = crate::mcp::Server::parse(&utf8(args.next(), "--mcp-server")?)?;
                if options
                    .mcp_servers
                    .iter()
                    .any(|given| given.name == server.name)
                {
                    return Err(Error::DuplicateMcpServer(server.name));
                }
                options.mcp_servers.push(server);
            }
            Some("--continuation") => {
                let id = utf8(args.next(), "--continuation")?;
                options.continuation = Some(id.parse().map_err(|_| Error::InvalidThread(id))?);
            }
            Some("--thread") => {
                let id = utf8(args.next(), "--thread")?;
                options.thread = Some(id.parse().map_err(|_| Error::InvalidThread(id))?);
            }
            Some(flag @ ("--brief-file" | "--muted-brief-file")) => {
                options.muted_brief = flag == "--muted-brief-file";
                let option = if options.muted_brief {
                    "--muted-brief-file"
                } else {
                    "--brief-file"
                };
                options.brief_file = Some(args.next().ok_or(Error::MissingValue(option))?.into());
            }
            Some("--find-file") => {
                options.find_file = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--find-file"))?
                        .into(),
                );
            }
            Some("--brief-from") => {
                let name = utf8(args.next(), "--brief-from")?;
                options.brief_from = Some(name.parse().map_err(|_| Error::UnknownAgent(name))?);
            }
            Some("--") => {
                let rest: Vec<OsString> = args.by_ref().collect();
                options.agent = match agent {
                    Some(agent) => AgentChoice::Builtin { agent, args: rest },
                    None => {
                        let mut rest = rest.into_iter();
                        let program = rest.next().ok_or(Error::EmptyCommand)?;
                        AgentChoice::Command {
                            program,
                            args: rest.collect(),
                        }
                    }
                };
                return choosable(options);
            }
            Some(name) if !name.starts_with('-') && agent.is_none() => {
                agent = Some(
                    name.parse::<Agent>()
                        .map_err(|_| Error::UnknownAgent(name.to_owned()))?,
                );
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    let agent = agent.ok_or(Error::MissingAgent)?;
    options.agent = AgentChoice::Builtin {
        agent,
        args: Vec::new(),
    };
    choosable(options)
}

/// `options`, with agent switching enabled for every built-in agent and
/// refused only for a custom command (`-- COMMAND`).
fn choosable(mut options: Options) -> Result<Parsed, Error> {
    if options.continuation.is_some()
        && (options.load.is_some()
            || options.thread.is_some()
            || options.brief_file.is_some()
            || options.find_file.is_some()
            || options.adapter
            || matches!(options.agent, AgentChoice::Command { .. }))
    {
        return Err(Error::Continuation);
    }
    if let Some(id) = options.thread {
        use sheprd_chat_protocol::continuation::{self, Fence};
        let incoming = || {
            sheprd_chat_protocol::thread::threads_dir().is_some_and(|dir| {
                matches!(
                    continuation::read(&dir, id),
                    Ok(Some(Fence::Receiving { .. } | Fence::Arrived { .. }))
                )
            })
        };
        if matches!(options.agent, AgentChoice::Command { .. })
            || (options.load.is_none() && !options.headless && !incoming())
        {
            return Err(Error::ThreadWithoutLoad);
        }
    }
    match &options.agent {
        AgentChoice::Builtin { .. } => options.choose = true,
        AgentChoice::Command { .. } if options.choose => return Err(Error::ChooseCommand),
        AgentChoice::Command { .. } => options.choose = false,
    }
    Ok(Parsed::Run(options))
}

/// A subcommand's arguments, or `None` when any of them asks for help.
fn unless_help(args: impl Iterator<Item = OsString>) -> Option<std::vec::IntoIter<OsString>> {
    let args: Vec<OsString> = args.collect();
    let help = args
        .iter()
        .any(|arg| matches!(arg.to_str(), Some("-h" | "--help")));
    (!help).then(|| args.into_iter())
}

/// The agent whose native transcript `mirror` or `observe` reads.
fn transcript_agent(name: Option<&OsStr>) -> Result<TranscriptAgent, Error> {
    name.and_then(OsStr::to_str)
        .and_then(|name| name.parse::<Agent>().ok())
        .and_then(|agent| TranscriptAgent::try_from(agent).ok())
        .ok_or(Error::TranscriptAgent)
}

fn mirror(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let agent = transcript_agent(args.next().as_deref())?;
    let path = args.next().ok_or(Error::MissingValue("mirror FILE"))?;
    let mut options = MirrorOptions {
        agent,
        endpoint: None,
        pane: None,
        path: path.into(),
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--pane") => options.pane = Some(utf8(args.next(), "--pane")?),
            Some("--endpoint") => {
                let id = utf8(args.next(), "--endpoint")?;
                options.endpoint = Some(id.parse().map_err(|_| Error::InvalidEndpoint(id))?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Mirror(options))
}

fn t3(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let first = utf8(args.next(), "t3 THREAD")?;
    let mut new = (first == "--new").then(|| sheprd_t3::launch::Request {
        cwd: PathBuf::from("."),
        ..sheprd_t3::launch::Request::default()
    });
    let mut base = None;
    let mut branch = None;
    let mut endpoint = None;
    let mut pane = None;
    let mut server = None;
    let mut token_file = None;
    while let Some(arg) = args.next() {
        if let Some(new) = &mut new {
            match arg.to_str() {
                Some("--cwd") => {
                    new.cwd = PathBuf::from(args.next().ok_or(Error::MissingValue("--cwd"))?);
                    continue;
                }
                Some("--prompt") => {
                    new.prompt = Some(utf8(args.next(), "--prompt")?);
                    continue;
                }
                Some("--provider") => {
                    new.provider = Some(utf8(args.next(), "--provider")?);
                    continue;
                }
                Some("--model") => {
                    new.model = Some(utf8(args.next(), "--model")?);
                    continue;
                }
                Some("--title") => {
                    new.title = Some(utf8(args.next(), "--title")?);
                    continue;
                }
                Some("--mode") => {
                    new.runtime_mode = utf8(args.next(), "--mode")?.parse()?;
                    continue;
                }
                Some("--plan") => {
                    new.interaction_mode = sheprd_t3::launch::InteractionMode::Plan;
                    continue;
                }
                Some("--base") => {
                    base = Some(utf8(args.next(), "--base")?);
                    continue;
                }
                Some("--branch") => {
                    branch = Some(utf8(args.next(), "--branch")?);
                    continue;
                }
                _ => {}
            }
        }
        match arg.to_str() {
            Some("--pane") => pane = Some(utf8(args.next(), "--pane")?),
            Some("--server") => server = Some(utf8(args.next(), "--server")?),
            Some("--token-file") => {
                token_file = Some(PathBuf::from(
                    args.next().ok_or(Error::MissingValue("--token-file"))?,
                ));
            }
            Some("--endpoint") => {
                let id = utf8(args.next(), "--endpoint")?;
                endpoint = Some(id.parse().map_err(|_| Error::InvalidEndpoint(id))?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    let thread = match new {
        Some(mut new) => {
            new.worktree = match (base, branch) {
                (Some(base), branch) => Some(sheprd_t3::launch::NewWorktree { base, branch }),
                (None, Some(_)) => return Err(Error::BranchWithoutBase),
                (None, None) => None,
            };
            T3Thread::New(new)
        }
        None => T3Thread::Existing(first),
    };
    Ok(Parsed::T3(T3Options {
        endpoint,
        pane,
        server,
        thread,
        token_file: token_file.ok_or(Error::MissingValue("--token-file"))?,
    }))
}

fn observe(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let agent = transcript_agent(args.next().as_deref())?;
    let session = utf8(args.next(), "observe SESSION_ID")?;
    uuid::Uuid::parse_str(&session).map_err(|_| Error::ObserveIdentity)?;
    let pid = utf8(args.next(), "observe PID")?
        .parse::<NonZeroU32>()
        .map_err(|_| Error::ObserveIdentity)?
        .get();
    let started = utf8(args.next(), "observe START_TICKS")?
        .parse::<NonZeroU64>()
        .map_err(|_| Error::ObserveIdentity)?
        .get();
    let mut pane = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--pane") => pane = Some(utf8(args.next(), "--pane")?),
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Observe(ObserveOptions {
        agent,
        pane,
        pid,
        session,
        started,
    }))
}

fn utf8(value: Option<OsString>, option: &'static str) -> Result<String, Error> {
    value
        .ok_or(Error::MissingValue(option))?
        .into_string()
        .map_err(|_| Error::NotUtf8(option))
}

#[cfg(test)]
mod tests;
