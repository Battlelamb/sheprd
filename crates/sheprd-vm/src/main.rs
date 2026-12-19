//! `sheprd-vm serve SERVICE`, as launchd runs it.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--version"] => {
            println!(
                "sheprd-vm {}",
                option_env!("HERDR_RELEASE_VERSION").unwrap_or("dev")
            );
            ExitCode::SUCCESS
        }
        #[cfg(target_os = "macos")]
        ["serve", service] => {
            tracing_subscriber::fmt()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .init();
            match sheprd_vm::daemon::serve(service) {
                Ok(never) => match never {},
                Err(error) => {
                    tracing::error!(%error, "Cannot serve");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("Usage: sheprd-vm serve SERVICE\nSheprd has launchd run this on a Mac.");
            ExitCode::from(2)
        }
    }
}
