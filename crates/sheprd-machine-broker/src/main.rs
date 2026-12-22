//! `sheprd-machine-broker`: standalone shared virtual machine broker daemon,
//! MCP server (stdio & authenticated Streamable HTTP), token manager, and
//! background service installer.

use sheprd_machine_broker::{
    BrokerEngine, HostBackend, HttpMcpConfig, TokenStore, mcp, server, service,
};
use sheprd_machine_broker_client::{
    Client, paths,
    protocol::{Owner, OwnerContext, OwnerKind},
    workspace,
};
use std::{
    io::{BufReader, stdin, stdout},
    net::SocketAddr,
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
};

#[cfg(target_os = "macos")]
mod phone;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("sheprd-machine-broker: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let Some(command) = args.first().map(String::as_str) else {
        print_usage();
        return Err("missing subcommand".into());
    };
    let rest = &args[1..];
    match command {
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        "-V" | "--version" => {
            println!("sheprd-machine-broker {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "serve" => cmd_serve(rest),
        #[cfg(target_os = "macos")]
        "host-phones" | "host-phone" if rest.is_empty() => {
            phone::run(command == "host-phones").map_err(|error| error.to_string())
        }
        #[cfg(target_os = "macos")]
        "host-certificate" if rest.len() == 1 => {
            let pem = mcp::http::identity::certificate(std::path::Path::new(&rest[0]))
                .map_err(|error| error.to_string())?;
            print!("{pem}");
            Ok(())
        }
        #[cfg(target_os = "macos")]
        "host-bridge" if (4..=11).contains(&rest.len()) => {
            mcp::http::host::run(PathBuf::from(&rest[0]), &rest[1..])
                .map_err(|error| error.to_string())
        }
        "mcp" => cmd_mcp(rest),
        "status" => cmd_status(rest),
        "audit" => cmd_audit(rest),
        "disconnect" => cmd_disconnect(rest),
        "token" => cmd_token(rest),
        "service" => cmd_service(rest),
        other => {
            print_usage();
            Err(format!("unknown subcommand: {other}"))
        }
    }
}

fn print_usage() {
    eprintln!(
        "Usage:\n\
  sheprd-machine-broker serve [--socket PATH] [--mcp-http ADDR] [--tokens PATH]\n\
  sheprd-machine-broker mcp [--socket PATH] [--owner-id ID] [--owner-label LABEL] [--project NAME [--worktree NAME]] [--ttl SECONDS]\n\
    Use tools/list for VM controls including vm_settings, vm_configure, vm_frame,\n\
    vm_file_read, vm_file_write, vm_clipboard_read and vm_clipboard_write. Get a live preview at GET /mcp/watch\n\
    with Authorization, Mcp-Session-Id and X-Sheprd-Machine headers.\n\
  macOS host-certificate DIR prints the public TLS certificate for Sheprd Host Sharing.\n\
  macOS host-bridge, host-phones and host-phone are private to Sheprd Host Sharing. VM tokens never grant host access.\n\
  sheprd-machine-broker status [--socket PATH] [--json]\n\
  sheprd-machine-broker audit [--socket PATH] [--since N] [--limit N] [--json]\n\
  sheprd-machine-broker disconnect [--socket PATH] [--tokens PATH] [--reason TEXT]\n\
  sheprd-machine-broker token create --label LABEL [--kind agent|automation] [--tokens PATH]\n\
  sheprd-machine-broker token list [--tokens PATH] [--json]\n\
  sheprd-machine-broker token revoke ID [--tokens PATH]\n\
  sheprd-machine-broker token revoke-all [--tokens PATH]\n\
  sheprd-machine-broker service install|uninstall|status [--socket PATH] [--mcp-http ADDR] [--tokens PATH]"
    );
}

#[derive(Default)]
struct Options {
    socket: Option<PathBuf>,
    tokens: Option<PathBuf>,
    mcp_http: Option<String>,
    json: bool,
    since: Option<u64>,
    limit: Option<u32>,
    owner_id: Option<String>,
    owner_label: Option<String>,
    project: Option<String>,
    worktree: Option<String>,
    ttl: Option<u64>,
    label: Option<String>,
    kind: Option<String>,
    reason: Option<String>,
    positional: Vec<String>,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" => opts.socket = Some(PathBuf::from(next_value(args, &mut i, "--socket")?)),
            "--tokens" => opts.tokens = Some(PathBuf::from(next_value(args, &mut i, "--tokens")?)),
            "--mcp-http" => {
                opts.mcp_http = Some(next_value(args, &mut i, "--mcp-http")?.to_owned())
            }
            "--json" => opts.json = true,
            "--since" => {
                let raw = next_value(args, &mut i, "--since")?;
                opts.since = Some(
                    raw.parse::<u64>()
                        .map_err(|_| format!("invalid --since value: {raw}"))?,
                );
            }
            "--limit" => {
                let raw = next_value(args, &mut i, "--limit")?;
                opts.limit = Some(
                    raw.parse::<u32>()
                        .map_err(|_| format!("invalid --limit value: {raw}"))?,
                );
            }
            "--owner-id" => {
                opts.owner_id = Some(next_value(args, &mut i, "--owner-id")?.to_owned())
            }
            "--owner-label" => {
                opts.owner_label = Some(next_value(args, &mut i, "--owner-label")?.to_owned())
            }
            "--project" => opts.project = Some(next_value(args, &mut i, "--project")?.to_owned()),
            "--worktree" => {
                opts.worktree = Some(next_value(args, &mut i, "--worktree")?.to_owned())
            }
            "--ttl" => {
                let raw = next_value(args, &mut i, "--ttl")?;
                opts.ttl = Some(
                    raw.parse::<u64>()
                        .map_err(|_| format!("invalid --ttl value: {raw}"))?,
                );
            }
            "--label" => opts.label = Some(next_value(args, &mut i, "--label")?.to_owned()),
            "--kind" => opts.kind = Some(next_value(args, &mut i, "--kind")?.to_owned()),
            "--reason" => opts.reason = Some(next_value(args, &mut i, "--reason")?.to_owned()),
            other if other.starts_with('-') => return Err(format!("unknown option: {other}")),
            other => opts.positional.push(other.to_owned()),
        }
        i += 1;
    }
    Ok(opts)
}

fn next_value<'a>(args: &'a [String], index: &mut usize, flag: &str) -> Result<&'a str, String> {
    *index += 1;
    args.get(*index)
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn resolve_socket(opts: &Options) -> Result<PathBuf, String> {
    match &opts.socket {
        Some(path) => Ok(path.clone()),
        None => paths::default_socket_path().map_err(|error| error.to_string()),
    }
}

fn resolve_tokens(opts: &Options) -> Result<PathBuf, String> {
    match &opts.tokens {
        Some(path) => Ok(path.clone()),
        None => paths::default_tokens_path().map_err(|error| error.to_string()),
    }
}

fn cmd_serve(args: &[String]) -> Result<(), String> {
    let opts = parse_options(args)?;
    let socket = resolve_socket(&opts)?;
    let engine = Arc::new(BrokerEngine::new(HostBackend::new()));
    // Before anyone can connect, so no agent slips past the person's rules.
    if let Err(error) =
        engine.keep_settings(resolve_tokens(&opts)?.with_file_name(paths::SETTINGS_NAME))
    {
        tracing::warn!(%error, "Agents get the strictest rules until the settings are set again");
    }
    let handle =
        server::serve_on(&socket, Arc::clone(&engine)).map_err(|error| error.to_string())?;
    if let Err(error) =
        engine.keep_history(resolve_tokens(&opts)?.with_file_name(paths::HISTORY_NAME))
    {
        tracing::warn!(%error, "Machine history is off");
    }
    tracing::info!(socket = %handle.socket_path().display(), "Machine broker listening");

    let _http_handle = if let Some(addr_raw) = opts.mcp_http.as_deref() {
        let bind: SocketAddr = addr_raw
            .parse()
            .map_err(|_| format!("invalid --mcp-http address: {addr_raw}"))?;
        let tokens_path = resolve_tokens(&opts)?;
        let tokens = Arc::new(TokenStore::new(tokens_path));
        let config = HttpMcpConfig {
            bind,
            ..HttpMcpConfig::loopback(bind.port())
        };
        let http_handle = mcp::http::serve_http(config, Arc::clone(&engine), tokens)
            .map_err(|error| error.to_string())?;
        tracing::info!(url = %http_handle.url(), "Streamable HTTP MCP listening");
        Some(http_handle)
    } else {
        None
    };

    #[cfg(target_os = "macos")]
    {
        // Pump the main run loop so `sheprd-vm` XPC replies delivered on
        // `DispatchQueue::main()` are processed while worker threads serve sockets.
        let run_loop = objc2_foundation::NSRunLoop::mainRunLoop();
        loop {
            run_loop.run();
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        loop {
            std::thread::park();
        }
    }
}

/// Where the MCP client works: the names it was started with, else those of
/// the checkout it was started in.
fn mcp_context(
    project: Option<String>,
    worktree: Option<String>,
) -> Result<Option<OwnerContext>, String> {
    match (project, worktree) {
        (Some(project), worktree) => OwnerContext::new(project, worktree)
            .map(Some)
            .map_err(|error| error.to_string()),
        (None, Some(_)) => Err("--worktree requires --project".into()),
        (None, None) => Ok(std::env::current_dir()
            .ok()
            .and_then(|dir| workspace::context_of(&dir))),
    }
}

fn cmd_mcp(args: &[String]) -> Result<(), String> {
    let opts = parse_options(args)?;
    let socket = resolve_socket(&opts)?;
    let owner_id = opts
        .owner_id
        .unwrap_or_else(|| format!("mcp-stdio-{}", std::process::id()));
    let adopt_client_label = opts.owner_label.is_none();
    let owner_label = opts.owner_label.unwrap_or_else(|| "MCP Client".to_owned());
    let context = mcp_context(opts.project, opts.worktree)?;
    let owner = Owner::new(owner_id, owner_label, OwnerKind::Agent)
        .map_err(|error| error.to_string())?
        .with_context(context);
    let handler = mcp::BrokerMcpHandler::new(
        mcp::SocketTransport::new(socket, owner.clone()),
        owner,
        adopt_client_label,
        opts.ttl,
    );
    mcp::serve_stdio(BufReader::new(stdin()), stdout(), handler).map_err(|error| error.to_string())
}

fn cmd_status(args: &[String]) -> Result<(), String> {
    let opts = parse_options(args)?;
    let socket = resolve_socket(&opts)?;
    let mut client = Client::connect(&socket).map_err(|error| error.to_string())?;
    let (machines, images, capacity) = client.status().map_err(|error| error.to_string())?;
    if opts.json {
        let value = serde_json::json!({
            "machines": machines,
            "images": images,
            "capacity": capacity,
        });
        let text = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
        println!("{text}");
    } else {
        println!(
            "Capacity: {} in use, {} external, {} available (limit {})",
            capacity.in_use, capacity.other_vms, capacity.available, capacity.limit
        );
        println!("Machines ({}):", machines.len());
        for machine in machines {
            let driver = machine
                .driver
                .as_ref()
                .map(|lease| format!(" [driver: {}]", lease.owner.display_name()))
                .unwrap_or_default();
            println!(
                "  {} ({:?}, {:?}, watchers={}){}",
                machine.name, machine.guest_os, machine.state, machine.watchers, driver
            );
        }
        println!("Images ({}):", images.len());
        for image in images {
            println!("  {} ({:?})", image.name, image.guest_os);
        }
    }
    Ok(())
}

fn cmd_audit(args: &[String]) -> Result<(), String> {
    let opts = parse_options(args)?;
    let socket = resolve_socket(&opts)?;
    let mut client = Client::connect(&socket).map_err(|error| error.to_string())?;
    let entries = client
        .audit(opts.since, opts.limit)
        .map_err(|error| error.to_string())?;
    if opts.json {
        let text = serde_json::to_string_pretty(&entries).map_err(|error| error.to_string())?;
        println!("{text}");
    } else {
        for entry in entries {
            let machine = entry.machine.as_deref().unwrap_or("-");
            let owner = entry
                .owner
                .as_ref()
                .map_or_else(|| "-".to_owned(), Owner::display_name);
            println!(
                "#{} {} machine={} owner={} outcome={}",
                entry.seq, entry.action, machine, owner, entry.outcome
            );
        }
    }
    Ok(())
}

fn cmd_disconnect(args: &[String]) -> Result<(), String> {
    let opts = parse_options(args)?;
    let socket = resolve_socket(&opts)?;
    let tokens_path = resolve_tokens(&opts)?;
    let revoked_tokens = TokenStore::new(&tokens_path)
        .revoke_all()
        .map_err(|error| error.to_string())?;

    let owner = Owner::new("broker-cli-human", "Human CLI", OwnerKind::Human)
        .map_err(|error| error.to_string())?;
    let preempted = match Client::connect(&socket) {
        Ok(mut client) => client
            .emergency_disconnect(owner, opts.reason)
            .map_err(|error| error.to_string())?,
        Err(error) => {
            println!("Revoked {revoked_tokens} HTTP MCP token(s); broker not running ({error})");
            return Ok(());
        }
    };
    println!(
        "Emergency disconnect complete: preempted {} machine(s) [{}], revoked {} HTTP MCP token(s)",
        preempted.len(),
        preempted.join(", "),
        revoked_tokens
    );
    Ok(())
}

fn cmd_token(args: &[String]) -> Result<(), String> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err("token requires a subcommand: create, list, revoke, or revoke-all".into());
    };
    let opts = parse_options(&args[1..])?;
    let store = TokenStore::new(resolve_tokens(&opts)?);
    match action {
        "create" => {
            let label = opts
                .label
                .ok_or_else(|| "token create requires --label LABEL".to_owned())?;
            let kind = match opts.kind.as_deref().unwrap_or("agent") {
                "agent" => OwnerKind::Agent,
                "automation" => OwnerKind::Automation,
                other => {
                    return Err(format!(
                        "invalid --kind '{other}'; expected 'agent' or 'automation'"
                    ));
                }
            };
            let (summary, raw_token) = store
                .create(label, kind)
                .map_err(|error| error.to_string())?;
            if opts.json {
                let value = serde_json::json!({
                    "id": summary.id,
                    "label": summary.label,
                    "owner_kind": summary.owner_kind,
                    "token": raw_token,
                });
                let text =
                    serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
                println!("{text}");
            } else {
                println!("Created token {} ({})", summary.id, summary.label);
                println!("Bearer token (shown once): {raw_token}");
            }
            Ok(())
        }
        "list" => {
            let list = store.list().map_err(|error| error.to_string())?;
            if opts.json {
                let text =
                    serde_json::to_string_pretty(&list).map_err(|error| error.to_string())?;
                println!("{text}");
            } else if list.is_empty() {
                println!("No MCP tokens issued.");
            } else {
                for token in list {
                    let state = if token.revoked { "revoked" } else { "active" };
                    println!(
                        "{}  {:10}  {:?}  {}",
                        token.id, state, token.owner_kind, token.label
                    );
                }
            }
            Ok(())
        }
        "revoke" => {
            let id = opts
                .positional
                .first()
                .ok_or_else(|| "token revoke requires a token ID".to_owned())?;
            let changed = store.revoke(id).map_err(|error| error.to_string())?;
            if changed {
                println!("Revoked token {id}");
            } else {
                println!("Token {id} not found or already revoked");
            }
            Ok(())
        }
        "revoke-all" => {
            let count = store.revoke_all().map_err(|error| error.to_string())?;
            println!("Revoked {count} active token(s)");
            Ok(())
        }
        other => Err(format!("unknown token subcommand: {other}")),
    }
}

fn cmd_service(args: &[String]) -> Result<(), String> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err("service requires a subcommand: install, uninstall, or status".into());
    };
    let opts = parse_options(&args[1..])?;
    match action {
        "install" => {
            let program = std::env::current_exe().map_err(|error| error.to_string())?;
            let state_dir = paths::default_state_dir().map_err(|error| error.to_string())?;
            let config = service::ServiceConfig {
                program,
                socket: opts.socket,
                mcp_http: opts.mcp_http,
                tokens: opts.tokens,
                log_path: state_dir.join("machine-broker.log"),
            };
            let status = service::install(&config).map_err(|error| error.to_string())?;
            println!(
                "Installed service at {} (running={})",
                status.definition_path.display(),
                status.running
            );
            Ok(())
        }
        "uninstall" => {
            service::uninstall().map_err(|error| error.to_string())?;
            println!("Uninstalled machine broker service");
            Ok(())
        }
        "status" => {
            let status = service::status().map_err(|error| error.to_string())?;
            println!(
                "installed={} running={} path={}",
                status.installed,
                status.running,
                status.definition_path.display()
            );
            Ok(())
        }
        other => Err(format!("unknown service subcommand: {other}")),
    }
}
