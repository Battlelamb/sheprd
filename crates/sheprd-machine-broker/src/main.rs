//! `sheprd-machine-broker`: shared virtual machine broker daemon and CLI.
//!
//! Usage:
//! - `sheprd-machine-broker serve [--socket PATH]`
//! - `sheprd-machine-broker status [--socket PATH] [--json]`
//! - `sheprd-machine-broker audit [--socket PATH] [--since N] [--limit N] [--json]`

use sheprd_machine_broker::{BrokerEngine, HostBackend, server};
use sheprd_machine_broker_client::{Client, paths};
use std::{path::PathBuf, process::ExitCode, sync::Arc};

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
        "status" => cmd_status(rest),
        "audit" => cmd_audit(rest),
        other => {
            print_usage();
            Err(format!("unknown subcommand: {other}"))
        }
    }
}

fn print_usage() {
    eprintln!(
        "Usage:\n  sheprd-machine-broker serve [--socket PATH]\n  sheprd-machine-broker status [--socket PATH] [--json]\n  sheprd-machine-broker audit [--socket PATH] [--since N] [--limit N] [--json]"
    );
}

fn parse_socket(args: &[String]) -> Result<(PathBuf, bool, Option<u64>, Option<u32>), String> {
    let mut socket = None;
    let mut json = false;
    let mut since = None;
    let mut limit = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--socket requires a path".to_owned())?;
                socket = Some(PathBuf::from(value));
            }
            "--json" => json = true,
            "--since" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--since requires a sequence number".to_owned())?;
                since = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("invalid --since value: {value}"))?,
                );
            }
            "--limit" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--limit requires a count".to_owned())?;
                limit = Some(
                    value
                        .parse::<u32>()
                        .map_err(|_| format!("invalid --limit value: {value}"))?,
                );
            }
            other => return Err(format!("unknown option: {other}")),
        }
        i += 1;
    }
    let path = match socket {
        Some(path) => path,
        None => paths::default_socket_path().map_err(|error| error.to_string())?,
    };
    Ok((path, json, since, limit))
}

fn cmd_serve(args: &[String]) -> Result<(), String> {
    let (socket, _, _, _) = parse_socket(args)?;
    let engine = Arc::new(BrokerEngine::new(HostBackend::new()));
    let handle = server::serve_on(&socket, engine).map_err(|error| error.to_string())?;
    tracing::info!(socket = %handle.socket_path().display(), "Machine broker listening");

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

fn cmd_status(args: &[String]) -> Result<(), String> {
    let (socket, json, _, _) = parse_socket(args)?;
    let mut client = Client::connect(&socket).map_err(|error| error.to_string())?;
    let (machines, images, capacity) = client.status().map_err(|error| error.to_string())?;
    if json {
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
                .map(|lease| format!(" [driver: {}]", lease.owner.label))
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
    let (socket, json, since, limit) = parse_socket(args)?;
    let mut client = Client::connect(&socket).map_err(|error| error.to_string())?;
    let entries = client
        .audit(since, limit)
        .map_err(|error| error.to_string())?;
    if json {
        let text = serde_json::to_string_pretty(&entries).map_err(|error| error.to_string())?;
        println!("{text}");
    } else {
        for entry in entries {
            let machine = entry.machine.as_deref().unwrap_or("-");
            let owner = entry
                .owner
                .as_ref()
                .map(|owner| owner.label.as_str())
                .unwrap_or("-");
            println!(
                "#{} {} machine={} owner={} outcome={}",
                entry.seq, entry.action, machine, owner, entry.outcome
            );
        }
    }
    Ok(())
}
