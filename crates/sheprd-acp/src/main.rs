//! `herdr-acp`: runs an ACP agent in a terminal pane, draws the conversation
//! there, and lets Sheprd attach to it.

mod agent_auth;
mod agents;
mod app;
mod attach;
mod bot_mcp;
mod briefs;
mod claude;
mod cli;
mod codex;
mod context;
mod credit;
mod daemon;
mod display;
mod error;
mod files;
mod find;
mod harness;
mod herdr;
mod history;
mod known;
mod library;
mod locks;
mod mcp;
mod mirror;
#[cfg(feature = "integration-test")]
mod mockup;
mod multiplex;
mod observe;
mod pi;
mod pictures;
mod pod;
mod process;
mod project;
mod pty;
mod pull_requests;
mod rail_mcp;
mod relay;
mod restore;
mod resume;
mod rewind;
mod rpc;
mod session;
mod session_helpers;
mod signing;
mod steer_hook;
mod t3;
mod terminal_ux;
mod thread_mcp;
mod traces;
mod tui;
mod watch;

use std::{io::IsTerminal, process::ExitCode};

pub(crate) use error::{Error, Result};

fn main() -> ExitCode {
    // Detached holders and chat workers spawned by `sheprd-acp daemon` inherit
    // the daemon's blocked SIGTERM/SIGINT signal mask across `exec`. Clear it
    // immediately so shells and chat workers respond normally to Ctrl-C/SIGTERM.
    #[cfg(unix)]
    pty::unix::unblock_inherited_signals();
    sheprd_client::state_migration::log(&sheprd_client::state_migration::migrate_state());

    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if raw_args.is_empty() && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return match terminal_ux::run(terminal_ux::ClientCommand::Attach {
            target: None,
            state_dir: None,
        }) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        };
    }
    match cli::parse(raw_args) {
        Ok(cli::Parsed::Help) => {
            print!("{}", cli::HELP);
            #[cfg(feature = "integration-test")]
            println!(
                "\nTest chats:\n  sheprd-acp mockup FILE    Stream scripted replies from a JSON fixture (mockup --headless FILE for attach clients)"
            );
            ExitCode::SUCCESS
        }
        Ok(cli::Parsed::Version) => {
            println!("sheprd-acp {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(cli::Parsed::Daemon(command)) => match daemon::run(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Client(command)) => match terminal_ux::run(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Display(command)) => match display::run(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Agents { json }) => {
            let path = agents::search_path(
                std::env::var_os("PATH").as_deref(),
                std::env::home_dir().as_deref(),
            );
            let installed = agents::installed(Some(&path));
            if json {
                let report = known::inventory(installed, known::dir().as_deref());
                match serde_json::to_string(&report) {
                    Ok(text) => {
                        println!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("sheprd-acp: {error:#}");
                        ExitCode::FAILURE
                    }
                }
            } else {
                for agent in installed {
                    println!("{agent}");
                }
                ExitCode::SUCCESS
            }
        }
        Ok(cli::Parsed::Connect(id)) => match relay::run(&id) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Multiplex) => match multiplex::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Turns(id)) => match session::durable::inspect(id) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Rewind(command)) => match rewind::run(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Restore(id)) => match restore::core::run(id) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Session(command)) => {
            let discover = matches!(command, session_helpers::Command::Discover { .. });
            match session_helpers::run(command) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("sheprd-acp: {error:#}");
                    ExitCode::from(session_helpers::exit_code(discover, &error))
                }
            }
        }
        Ok(cli::Parsed::Library(command)) => match library::run(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Budget { thread, json }) => match session::budget::show(thread, json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Pod { request, json }) => match pod::run(request, json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Traces(command)) => match traces::run(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::ThreadMcp(id)) => match thread_mcp::run(id) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Gateway(agent)) => match sheprd_mcp::gateway::forward(agent) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::RailMcp(id)) => match rail_mcp::run(id) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::BotMcp(options)) => match bot_mcp::run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::BotPreamble(options)) => match bot_mcp::run_preamble(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::SteerPop(options)) => match steer_hook::run_pop(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::SteerInstall(options)) => match steer_hook::install::run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Mirror(options)) => match mirror::run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::T3(options)) => match t3::run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::Observe(options)) => match observe::run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::PtyHolder(options)) => match pty::run_holder(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("sheprd-acp: {error:#}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Parsed::PtyExec { program, args }) => pty::run_exec(&program, &args),
        #[cfg(feature = "integration-test")]
        Ok(cli::Parsed::Mockup { file, headless }) => {
            mockup_result(mockup::launch(&file, headless))
        }
        #[cfg(feature = "integration-test")]
        Ok(cli::Parsed::MockupServe(path)) => mockup_result(mockup::serve(&path)),
        Ok(cli::Parsed::Run(options)) => {
            let _ = sheprd_client::prompts::ensure_builtins_default();
            match app::run(options) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("sheprd-acp: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(error) => {
            eprintln!("sheprd-acp: {error}\n\nRun `sheprd-acp --help` for usage.");
            ExitCode::from(2)
        }
    }
}

#[cfg(feature = "integration-test")]
fn mockup_result(result: anyhow::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sheprd-acp mockup: {error:#}");
            ExitCode::FAILURE
        }
    }
}
