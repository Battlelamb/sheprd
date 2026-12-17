//! Stream 0 blocking client, daemon auto-start, `status`/`stop`, and
//! OS user service management (`systemd --user` on Linux, `launchd` on macOS,
//! Windows Task Scheduler on Windows).

pub(crate) mod windows;

use std::{
    collections::VecDeque,
    io::{self, BufReader, BufWriter},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

use serde_json::json;
use sheprd_client::private_endpoint::{Closer, Connection, Reader, Writer};
use sheprd_daemon::{
    paths::DaemonPaths,
    protocol::{
        ClientFrame, ClientKind, CommandId, DaemonInfoSnapshot, Event, Hello, Op,
        REVISION as PROTOCOL_REVISION, Reply, ReplyBody, Request, ServerFrame,
        VERSION as PROTOCOL_VERSION, Welcome, read_frame, write_frame,
    },
};

use super::{
    Error, Result,
    pty::{is_endpoint_unavailable, spawn_detached},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const AUTO_START_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(3);

/// Blocking Stream 0 RPC + Event client connected to `daemon.sock`.
pub(crate) struct DaemonClient {
    reader: BufReader<Reader>,
    writer: BufWriter<Writer>,
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    closer: Closer,
    buffered_events: VecDeque<Event>,
}

impl DaemonClient {
    /// Connects to `socket_path`, sends `Hello`, and returns `(Welcome, DaemonClient)`.
    pub(crate) fn connect(socket_path: &Path, after_seq: Option<u64>) -> Result<(Welcome, Self)> {
        let connection = Connection::connect(socket_path, CONNECT_TIMEOUT).map_err(|error| {
            if is_endpoint_unavailable(&error) {
                Error::NotRunning
            } else {
                Error::Io(error)
            }
        })?;
        Self::from_connection(connection, after_seq)
    }

    pub(crate) fn from_connection(
        connection: Connection,
        after_seq: Option<u64>,
    ) -> Result<(Welcome, Self)> {
        let (mut reader, writer, closer) = connection.split()?;
        let mut writer = BufWriter::new(writer);
        let hello = ClientFrame::Hello(Hello {
            client: ClientKind::Cli,
            version: PROTOCOL_VERSION,
            revision: PROTOCOL_REVISION,
            after_seq,
        });
        write_frame(&mut writer, &hello).map_err(Error::Core)?;
        super::pty::set_read_timeout(&mut reader, Some(Duration::from_secs(5)))?;
        let mut reader = BufReader::new(reader);
        let welcome = match read_frame::<_, ServerFrame>(&mut reader).map_err(Error::Core)? {
            Some(ServerFrame::Welcome(welcome)) => welcome,
            _ => {
                return Err(Error::Handshake(
                    "daemon closed before sending Welcome".to_owned(),
                ));
            }
        };
        super::pty::set_read_timeout(reader.get_mut(), None)?;
        Ok((
            welcome,
            Self {
                reader,
                writer,
                closer,
                buffered_events: VecDeque::new(),
            },
        ))
    }

    pub(crate) fn call(&mut self, op: Op) -> Result<Reply> {
        self.call_with_id(CommandId::random(), op)
    }

    pub(crate) fn call_with_id(&mut self, id: CommandId, op: Op) -> Result<Reply> {
        let frame = ClientFrame::Request(Request { id, op });
        write_frame(&mut self.writer, &frame).map_err(Error::Core)?;
        loop {
            match read_frame::<_, ServerFrame>(&mut self.reader).map_err(Error::Core)? {
                Some(ServerFrame::Reply(reply)) if reply.id == id => return Ok(reply),
                Some(ServerFrame::Event(event)) => self.buffered_events.push_back(event),
                Some(ServerFrame::Reply(_)) | Some(ServerFrame::Welcome(_)) => {}
                None => return Err(Error::NotRunning),
            }
        }
    }

    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn next_event(&mut self, timeout: Duration) -> Result<Option<Event>> {
        if let Some(event) = self.buffered_events.pop_front() {
            return Ok(Some(event));
        }
        self.reader.get_mut().set_timeout(Some(timeout))?;
        let res = read_frame::<_, ServerFrame>(&mut self.reader);
        let _ = self.reader.get_mut().set_timeout(None);
        match res {
            Ok(Some(ServerFrame::Event(event))) => Ok(Some(event)),
            Ok(Some(_)) | Ok(None) => Ok(None),
            Err(sheprd_daemon::Error::ChatProtocol(sheprd_chat_protocol::Error::Io(err)))
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(sheprd_daemon::Error::Io(err))
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(Error::Core(error)),
        }
    }

    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn close(self) {
        self.closer.close();
    }
}

/// Ensures `sheprd-acp daemon` is running for `paths`, auto-starting a detached
/// background instance if `daemon.sock` is not currently reachable.
pub(crate) fn ensure_running(paths: &DaemonPaths) -> Result<()> {
    let socket_path = paths.daemon_socket_path()?;
    if ping_socket(&socket_path) {
        return Ok(());
    }
    paths.ensure_layout()?;
    let exe = std::env::current_exe()?;
    let mut command = sheprd_client::new_command(exe);
    command
        .arg("daemon")
        .arg("serve")
        .arg("--state-dir")
        .arg(paths.root())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _child = spawn_detached(&mut command)?;

    let deadline = Instant::now() + AUTO_START_TIMEOUT;
    while Instant::now() < deadline {
        if ping_socket(&socket_path) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(Error::StartTimeout)
}

fn ping_socket(socket_path: &Path) -> bool {
    let Ok((_, mut client)) = DaemonClient::connect(socket_path, None) else {
        return false;
    };
    matches!(
        client.call(Op::Ping),
        Ok(Reply {
            result: Ok(ReplyBody::Pong),
            ..
        })
    )
}

/// Implements `sheprd-acp daemon status [--json]`.
pub(crate) fn print_status(paths: &DaemonPaths, json_output: bool) -> Result<()> {
    let socket_path = paths.daemon_socket_path()?;
    let info = match DaemonClient::connect(&socket_path, None) {
        Ok((_, mut client)) => match client.call(Op::Info) {
            Ok(Reply {
                result: Ok(ReplyBody::Info(info)),
                ..
            }) => Some(*info),
            _ => None,
        },
        Err(Error::NotRunning) => None,
        Err(error) => return Err(error),
    };

    if json_output {
        let value = match info {
            Some(snapshot) => json!({
                "running": true,
                "state_dir": paths.root().display().to_string(),
                "info": snapshot,
            }),
            None => json!({
                "running": false,
                "state_dir": paths.root().display().to_string(),
            }),
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(sheprd_daemon::Error::from)?
        );
    } else if let Some(snapshot) = info {
        print_human_status(paths, &snapshot);
    } else {
        println!(
            "sheprd-acp daemon: stopped (state dir: {})",
            paths.root().display()
        );
    }
    Ok(())
}

fn print_human_status(paths: &DaemonPaths, info: &DaemonInfoSnapshot) {
    println!(
        "sheprd-acp daemon: running (pid {}, version {}, protocol v{}.{})",
        info.pid, info.version, info.protocol_version, info.protocol_revision
    );
    println!("  state dir: {}", paths.root().display());
    println!("  boot id:   {}", info.boot_id);
    println!("  uptime:    {} ms", info.uptime_ms);
    println!(
        "  sessions:  {} terminals, {} chats",
        info.terminal_count, info.chat_count
    );
    if let Some(kind) = info.last_shutdown_kind {
        println!("  previous shutdown: {kind}");
    }
    if let Some(revival) = info.revival {
        println!(
            "  revival:   {}/{} completed ({} failed)",
            revival.completed, revival.total, revival.failed
        );
    }
    #[cfg(windows)]
    if windows::windows_service_installed(paths.root()) {
        println!(
            "  service:   Windows logon task \"{}\" (installed)",
            windows::WINDOWS_TASK_NAME
        );
    }
}

/// Implements `sheprd-acp daemon stop`, gracefully shutting down the daemon
/// without stopping detached PTY holders or chat workers.
pub(crate) fn stop_daemon(paths: &DaemonPaths) -> Result<()> {
    let socket_path = paths.daemon_socket_path()?;
    let Ok((_, mut client)) = DaemonClient::connect(&socket_path, None) else {
        println!("sheprd-acp daemon is not running");
        return Ok(());
    };
    let pid = match client.call(Op::Info)? {
        Reply {
            result: Ok(ReplyBody::Info(info)),
            ..
        } => Some(info.pid),
        _ => None,
    };

    #[cfg(unix)]
    if let Some(pid) = pid {
        drop(client);
        super::lock::send_sigterm(pid)?;
    } else {
        let _ = client.call(Op::DrainAndReload);
        drop(client);
    }

    #[cfg(not(unix))]
    {
        let _ = pid;
        let _ = client.call(Op::DrainAndReload);
        drop(client);
    }

    let deadline = Instant::now() + STOP_TIMEOUT;
    while Instant::now() < deadline {
        if !ping_socket(&socket_path) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(Error::StopTimeout)
}

// -----------------------------------------------------------------------------
// User Service Management (systemd --user on Linux, launchd on macOS)
// -----------------------------------------------------------------------------

#[cfg_attr(not(any(target_os = "linux", all(test, unix))), allow(dead_code))]
pub(crate) const SYSTEMD_UNIT_NAME: &str = "sheprd-daemon.service";
#[cfg_attr(not(any(target_os = "macos", all(test, unix))), allow(dead_code))]
pub(crate) const LAUNCHD_LABEL: &str = "com.sheprd.daemon";

/// Renders the Linux `systemd --user` unit file for `sheprd-acp daemon`.
///
/// Uses `KillMode=process` so stopping or restarting the daemon leaves detached
/// `pty-holder` and chat worker processes running uninterrupted.
#[cfg_attr(not(any(target_os = "linux", all(test, unix))), allow(dead_code))]
pub(crate) fn render_systemd_unit(exe: &Path) -> String {
    let quoted = systemd_quote_path(exe);
    format!(
        "[Unit]\n\
         Description=Sheprd native session daemon\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={quoted} daemon serve\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         KillMode=process\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

#[cfg_attr(not(any(target_os = "linux", all(test, unix))), allow(dead_code))]
fn systemd_quote_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Renders the macOS `launchd` user LaunchAgent plist for `sheprd-acp daemon`.
///
/// Sets `AbandonProcessGroup = true` so detached `pty-holder` and chat worker
/// processes survive daemon upgrades and restarts.
#[cfg_attr(not(any(target_os = "macos", all(test, unix))), allow(dead_code))]
pub(crate) fn render_launchd_plist(exe: &Path) -> String {
    let escaped = xml_escape(&exe.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
           <key>Label</key>\n\
           <string>{LAUNCHD_LABEL}</string>\n\
           <key>ProgramArguments</key>\n\
           <array>\n\
             <string>{escaped}</string>\n\
             <string>daemon</string>\n\
             <string>serve</string>\n\
           </array>\n\
           <key>RunAtLoad</key>\n\
           <true/>\n\
           <key>KeepAlive</key>\n\
           <true/>\n\
           <key>AbandonProcessGroup</key>\n\
           <true/>\n\
         </dict>\n\
         </plist>\n"
    )
}

pub(super) fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg_attr(not(any(target_os = "linux", all(test, unix))), allow(dead_code))]
pub(crate) fn systemd_unit_path(config_dir: &Path) -> PathBuf {
    config_dir
        .join("systemd")
        .join("user")
        .join(SYSTEMD_UNIT_NAME)
}

#[cfg_attr(not(any(target_os = "macos", all(test, unix))), allow(dead_code))]
pub(crate) fn launchd_plist_path(home_dir: &Path) -> PathBuf {
    home_dir
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{LAUNCHD_LABEL}.plist"))
}

pub(crate) fn install_service() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let exe = std::env::current_exe()?;
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
            .ok_or(sheprd_daemon::Error::StateDirUnavailable)?;
        let unit_path = systemd_unit_path(&config_home);
        if let Some(parent) = unit_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&unit_path, render_systemd_unit(&exe))?;
        run_service_cmd("systemctl", &["--user", "daemon-reload"])?;
        run_service_cmd(
            "systemctl",
            &["--user", "enable", "--now", SYSTEMD_UNIT_NAME],
        )?;
        println!("Installed and started {}", unit_path.display());
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe()?;
        let home = std::env::home_dir().ok_or(sheprd_daemon::Error::StateDirUnavailable)?;
        let plist_path = launchd_plist_path(&home);
        if let Some(parent) = plist_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&plist_path, render_launchd_plist(&exe))?;
        let domain = format!("gui/{}", rustix::process::getuid().as_raw());
        let plist_str = plist_path.to_string_lossy().into_owned();
        if run_service_cmd("launchctl", &["bootstrap", &domain, &plist_str]).is_err() {
            run_service_cmd("launchctl", &["load", "-w", &plist_str])?;
        }
        println!("Installed and started {}", plist_path.display());
        Ok(())
    }
    #[cfg(windows)]
    {
        windows::install_windows_service()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Err(Error::ServiceUnsupportedPlatform)
    }
}

pub(crate) fn uninstall_service() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
            .ok_or(sheprd_daemon::Error::StateDirUnavailable)?;
        let unit_path = systemd_unit_path(&config_home);
        let _ = run_service_cmd(
            "systemctl",
            &["--user", "disable", "--now", SYSTEMD_UNIT_NAME],
        );
        match std::fs::remove_file(&unit_path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(Error::Io(err)),
        }
        let _ = run_service_cmd("systemctl", &["--user", "daemon-reload"]);
        println!("Removed {}", unit_path.display());
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::home_dir().ok_or(sheprd_daemon::Error::StateDirUnavailable)?;
        let plist_path = launchd_plist_path(&home);
        let target = format!("gui/{}/{LAUNCHD_LABEL}", rustix::process::getuid().as_raw());
        let plist_str = plist_path.to_string_lossy().into_owned();
        if run_service_cmd("launchctl", &["bootout", &target]).is_err() {
            let _ = run_service_cmd("launchctl", &["unload", "-w", &plist_str]);
        }
        match std::fs::remove_file(&plist_path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(Error::Io(err)),
        }
        println!("Removed {}", plist_path.display());
        Ok(())
    }
    #[cfg(windows)]
    {
        windows::uninstall_windows_service()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Err(Error::ServiceUnsupportedPlatform)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(super) fn run_service_cmd(command: &'static str, args: &[&str]) -> Result<()> {
    let output = sheprd_client::new_command(command).args(args).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(Error::ServiceCommand {
        command,
        status: output.status.code(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
}
