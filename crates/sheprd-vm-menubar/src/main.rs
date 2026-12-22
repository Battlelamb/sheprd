//! `sheprd-vm-menubar`: the Sheprd VM app, a window and a menu bar item for
//! this Mac's virtual machines and the agents that use them.

use sheprd_machine_broker_client::{Client, paths};
use sheprd_vm_menubar::{
    controller::ControllerConfig,
    model::{BrokerSnapshot, format_cli_summary},
};
use std::{net::SocketAddr, path::PathBuf, process::ExitCode};

#[cfg(target_os = "macos")]
mod app;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("sheprd-vm-menubar: {message}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    eprintln!(
        "Usage:\n\
  sheprd-vm-menubar [--socket PATH] [--tokens PATH] [--mcp-http ADDR] [--no-mcp-http] [--no-embedded-broker] [--broker-bin PATH] [--background] [--status-once]\n\n\
  --background  Start with only the menu bar item, as at login"
    );
}

fn run(args: &[String]) -> Result<(), String> {
    let mut socket: Option<PathBuf> = None;
    let mut tokens: Option<PathBuf> = None;
    let mut broker_bin: Option<String> = None;
    let mut mcp_http: Option<SocketAddr> = Some(ControllerConfig::default_http_bind());
    let mut embed_broker = true;
    let mut status_once = false;
    let mut background = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("sheprd-vm-menubar {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--socket" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--socket requires a path".to_owned())?;
                socket = Some(PathBuf::from(value));
            }
            "--tokens" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--tokens requires a path".to_owned())?;
                tokens = Some(PathBuf::from(value));
            }
            "--broker-bin" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--broker-bin requires a path".to_owned())?;
                broker_bin = Some(value.clone());
            }
            "--mcp-http" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--mcp-http requires a socket address".to_owned())?;
                let parsed: SocketAddr = value
                    .parse()
                    .map_err(|_| format!("invalid --mcp-http address: {value}"))?;
                mcp_http = Some(parsed);
            }
            "--no-mcp-http" => mcp_http = None,
            "--no-embedded-broker" => embed_broker = false,
            "--background" => background = true,
            "--status-once" => status_once = true,
            other => {
                print_usage();
                return Err(format!("unknown option: {other}"));
            }
        }
        i += 1;
    }

    let socket_path = match socket {
        Some(path) => path,
        None => paths::default_socket_path().map_err(|error| error.to_string())?,
    };
    let tokens_path = match tokens {
        Some(path) => path,
        None => paths::default_tokens_path().map_err(|error| error.to_string())?,
    };
    let broker_bin_path = broker_bin.unwrap_or_else(resolve_broker_binary);

    if status_once {
        return print_status_once(&socket_path, &tokens_path, &broker_bin_path);
    }

    let config = ControllerConfig {
        socket_path,
        tokens_path,
        broker_bin_path,
        embed_broker_if_offline: embed_broker,
        mcp_http_bind: mcp_http,
        login: std::env::current_exe()
            .ok()
            .zip(std::env::var_os("HOME"))
            .map(|(exe, home)| {
                sheprd_vm_menubar::prefs::LoginItem::new(std::path::Path::new(&home), &exe)
            }),
    };

    #[cfg(target_os = "macos")]
    {
        app::run(config, !background);
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (config, background);
        Err("sheprd-vm-menubar UI is only available on macOS (use --status-once or `sheprd-machine-broker` on other platforms)".into())
    }
}

fn resolve_broker_binary() -> String {
    if let Ok(exe) = std::env::current_exe()
        && let Some(found) = resolve_broker_binary_from(&exe)
    {
        return found.to_string_lossy().into_owned();
    }
    "sheprd-machine-broker".to_owned()
}

/// Locates `sheprd-machine-broker` relative to `exe`, checking:
/// 1. Same directory (standalone `SheprdVMMenuBar.app/Contents/MacOS/` or dev `target/`).
/// 2. Enclosing `Sheprd.app/Contents/MacOS/` when bundled under
///    `Sheprd.app/Contents/Helpers/SheprdVMMenuBar.app/Contents/MacOS/`.
fn resolve_broker_binary_from(exe: &std::path::Path) -> Option<PathBuf> {
    if let Some(dir) = exe.parent() {
        let sibling = dir.join("sheprd-machine-broker");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let enclosing_contents = exe.ancestors().nth(5)?;
    let bundled = enclosing_contents.join("MacOS/sheprd-machine-broker");
    bundled.is_file().then_some(bundled)
}

fn print_status_once(
    socket_path: &std::path::Path,
    tokens_path: &std::path::Path,
    broker_bin: &str,
) -> Result<(), String> {
    let active_tokens = sheprd_machine_broker::TokenStore::new(tokens_path)
        .active_count()
        .unwrap_or(0);
    let mut snapshot = BrokerSnapshot {
        socket_display: socket_path.display().to_string(),
        broker_bin_path: broker_bin.to_owned(),
        active_tokens,
        ..BrokerSnapshot::default()
    };
    if let Ok(mut client) = Client::connect(socket_path)
        && let Ok((machines, images, capacity)) = client.status()
    {
        snapshot.connected = true;
        snapshot.machines = machines;
        snapshot.images = images;
        snapshot.capacity = Some(capacity);
    }
    print!("{}", format_cli_summary(&snapshot));
    Ok(())
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
