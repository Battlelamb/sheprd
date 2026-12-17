//! Windows Task Scheduler logon service for `sheprd-acp daemon`.
//!
//! Mirrors `sheprd-notify` and `sheprd-remote-control`'s Windows Task Scheduler
//! XML pattern: writes a UTF-16LE Task Scheduler 1.2 XML file with a
//! `<LogonTrigger>` (`AtLogOn`), `<Hidden>true</Hidden>`, no execution time
//! limit (`PT0S`), battery-friendly settings, and `<RestartOnFailure>`, then
//! registers and runs it via `schtasks`. All XML generation and command
//! construction are pure and tested on every platform.

#![cfg_attr(not(windows), allow(dead_code))]

use std::{
    io,
    path::{Path, PathBuf},
};

use sheprd_client::task_scheduler::{utf16, windows_word};

use crate::daemon::{Error, Result};

/// Task Scheduler name registered under the current user's account.
pub(crate) const WINDOWS_TASK_NAME: &str = "Sheprd Session Daemon";
/// XML definition file stored inside the daemon's private state directory.
pub(crate) const WINDOWS_TASK_FILE: &str = "task.xml";

/// Path where the Windows Task Scheduler XML definition is persisted.
pub(crate) fn windows_task_path(state_dir: &Path) -> PathBuf {
    state_dir.join(WINDOWS_TASK_FILE)
}

/// Resolves the Windows `DOMAIN\USERNAME` (or `USERNAME`) principal name from
/// an injected environment lookup (for deterministic cross-platform tests).
pub(crate) fn windows_user_with(var: impl Fn(&str) -> Option<String>) -> Result<String> {
    let non_empty = |name: &str| var(name).filter(|v| !v.trim().is_empty());
    let name = non_empty("USERNAME").ok_or_else(|| {
        Error::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "USERNAME environment variable is not set",
        ))
    })?;
    Ok(match non_empty("USERDOMAIN") {
        Some(domain) => format!("{domain}\\{name}"),
        None => name,
    })
}

/// Renders a Windows Task Scheduler 1.2 XML definition that starts
/// `sheprd-acp daemon serve` when `user` signs in (`LogonTrigger`) with no
/// visible console window (`<Hidden>true</Hidden>`).
///
/// Written as XML rather than through `schtasks /TR` because `/TR` caps
/// command lines at 261 characters and cannot disable the default 72-hour
/// execution time limit or battery stop rules.
pub(crate) fn render_windows_task_xml(exe: &Path, user: &str) -> String {
    let command = super::xml_escape(&exe.to_string_lossy());
    let arguments = super::xml_escape(
        &["daemon", "serve"]
            .iter()
            .map(|word| windows_word(word))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let user = super::xml_escape(user);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
         <Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
         \x20 <RegistrationInfo>\r\n\
         \x20   <Description>Sheprd native session daemon</Description>\r\n\
         \x20 </RegistrationInfo>\r\n\
         \x20 <Triggers>\r\n\
         \x20   <LogonTrigger>\r\n\
         \x20     <Enabled>true</Enabled>\r\n\
         \x20     <UserId>{user}</UserId>\r\n\
         \x20   </LogonTrigger>\r\n\
         \x20 </Triggers>\r\n\
         \x20 <Principals>\r\n\
         \x20   <Principal id=\"Author\">\r\n\
         \x20     <UserId>{user}</UserId>\r\n\
         \x20     <LogonType>InteractiveToken</LogonType>\r\n\
         \x20     <RunLevel>LeastPrivilege</RunLevel>\r\n\
         \x20   </Principal>\r\n\
         \x20 </Principals>\r\n\
         \x20 <Settings>\r\n\
         \x20   <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
         \x20   <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
         \x20   <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
         \x20   <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n\
         \x20   <Hidden>true</Hidden>\r\n\
         \x20   <RestartOnFailure>\r\n\
         \x20     <Interval>PT1M</Interval>\r\n\
         \x20     <Count>3</Count>\r\n\
         \x20   </RestartOnFailure>\r\n\
         \x20 </Settings>\r\n\
         \x20 <Actions Context=\"Author\">\r\n\
         \x20   <Exec>\r\n\
         \x20     <Command>{command}</Command>\r\n\
         \x20     <Arguments>{arguments}</Arguments>\r\n\
         \x20   </Exec>\r\n\
         \x20 </Actions>\r\n\
         </Task>\r\n"
    )
}

/// Encodes rendered Task Scheduler XML as UTF-16LE with BOM, as required by
/// `schtasks /Create /XML`.
pub(crate) fn encode_windows_task_xml(xml: &str) -> Vec<u8> {
    utf16(xml)
}

/// `schtasks` argument lists for installing and starting the logon task.
/// Index 0 (`/End`) is best-effort because the task may not yet be running.
pub(crate) fn install_schtasks_args(xml_path: &Path) -> Vec<Vec<String>> {
    let xml = xml_path.to_string_lossy().into_owned();
    vec![
        vec!["/End".into(), "/TN".into(), WINDOWS_TASK_NAME.into()],
        vec![
            "/Create".into(),
            "/TN".into(),
            WINDOWS_TASK_NAME.into(),
            "/XML".into(),
            xml,
            "/F".into(),
        ],
        vec!["/Run".into(), "/TN".into(), WINDOWS_TASK_NAME.into()],
    ]
}

/// `schtasks` argument lists for stopping and removing the logon task.
pub(crate) fn uninstall_schtasks_args() -> Vec<Vec<String>> {
    vec![
        vec!["/End".into(), "/TN".into(), WINDOWS_TASK_NAME.into()],
        vec![
            "/Delete".into(),
            "/TN".into(),
            WINDOWS_TASK_NAME.into(),
            "/F".into(),
        ],
    ]
}

#[cfg(windows)]
pub(crate) fn install_windows_service() -> Result<()> {
    let exe = std::env::current_exe()?;
    let paths = sheprd_daemon::paths::DaemonPaths::discover()?;
    paths.ensure_layout()?;
    let user = windows_user_with(|name| std::env::var(name).ok())?;
    let xml_path = windows_task_path(paths.root());
    let xml = render_windows_task_xml(&exe, &user);
    std::fs::write(&xml_path, encode_windows_task_xml(&xml))?;

    for (idx, args) in install_schtasks_args(&xml_path).iter().enumerate() {
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let res = super::run_service_cmd("schtasks", &arg_refs);
        if idx == 0 {
            // Stopping a task that is not yet registered/running is expected to fail.
            let _ = res;
        } else {
            res?;
        }
    }
    println!(
        "Installed and started Windows logon task \"{WINDOWS_TASK_NAME}\" ({})",
        xml_path.display()
    );
    Ok(())
}

#[cfg(windows)]
pub(crate) fn uninstall_windows_service() -> Result<()> {
    for args in uninstall_schtasks_args() {
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let _ = super::run_service_cmd("schtasks", &arg_refs);
    }
    let paths = sheprd_daemon::paths::DaemonPaths::discover()?;
    let xml_path = windows_task_path(paths.root());
    match std::fs::remove_file(&xml_path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(Error::Io(err)),
    }
    println!("Removed Windows logon task \"{WINDOWS_TASK_NAME}\"");
    Ok(())
}

/// Returns `true` when the Windows Task Scheduler XML definition file exists
/// under `state_dir`.
#[cfg(windows)]
pub(crate) fn windows_service_installed(state_dir: &Path) -> bool {
    windows_task_path(state_dir).is_file()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::daemon::pty::{WINDOWS_DETACHED_FALLBACK_FLAGS, WINDOWS_DETACHED_FLAGS};

    #[test]
    fn windows_task_xml_escapes_paths_uses_logon_trigger_and_hides_console() {
        let exe = Path::new(r"C:\Program Files\Sheprd & Co\sheprd-acp.exe");
        let xml = render_windows_task_xml(exe, r"WORKSTATION\Me & You");

        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n"));
        assert!(xml.contains("<LogonTrigger>\r\n      <Enabled>true</Enabled>\r\n      <UserId>WORKSTATION\\Me &amp; You</UserId>"));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Hidden>true</Hidden>"));
        assert!(xml.contains("<RestartOnFailure>"));
        assert!(
            xml.contains(r"<Command>C:\Program Files\Sheprd &amp; Co\sheprd-acp.exe</Command>")
        );
        assert!(xml.contains("<Arguments>daemon serve</Arguments>"));

        // Encoded XML must start with UTF-16LE BOM (0xFF, 0xFE) and round-trip.
        let encoded = encode_windows_task_xml(&xml);
        assert_eq!(&encoded[..2], &[0xFF, 0xFE]);
        let units: Vec<u16> = encoded[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        assert_eq!(String::from_utf16(&units).unwrap(), xml);
    }

    #[test]
    fn windows_user_resolution_formats_domain_and_requires_username() {
        let with_domain = windows_user_with(|k| match k {
            "USERNAME" => Some("alice".into()),
            "USERDOMAIN" => Some("CORP".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(with_domain, r"CORP\alice");

        let no_domain = windows_user_with(|k| match k {
            "USERNAME" => Some("alice".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(no_domain, "alice");

        assert!(windows_user_with(|_| None).is_err());
    }

    #[test]
    fn schtasks_install_and_uninstall_commands_match_expected_sequence() {
        let state = Path::new(r"C:\Users\alice\AppData\Local\sheprd\daemon");
        let xml_path = windows_task_path(state);
        assert_eq!(xml_path, state.join("task.xml"));

        let install = install_schtasks_args(&xml_path);
        assert_eq!(install.len(), 3);
        assert_eq!(install[0], ["/End", "/TN", WINDOWS_TASK_NAME]);
        assert_eq!(
            install[1],
            [
                "/Create",
                "/TN",
                WINDOWS_TASK_NAME,
                "/XML",
                &xml_path.to_string_lossy(),
                "/F"
            ]
        );
        assert_eq!(install[2], ["/Run", "/TN", WINDOWS_TASK_NAME]);

        let uninstall = uninstall_schtasks_args();
        assert_eq!(uninstall.len(), 2);
        assert_eq!(uninstall[0], ["/End", "/TN", WINDOWS_TASK_NAME]);
        assert_eq!(uninstall[1], ["/Delete", "/TN", WINDOWS_TASK_NAME, "/F"]);
    }

    #[test]
    fn windows_detached_creation_flags_include_breakaway_and_no_window() {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        assert_eq!(
            WINDOWS_DETACHED_FLAGS,
            CREATE_NEW_PROCESS_GROUP
                | DETACHED_PROCESS
                | CREATE_BREAKAWAY_FROM_JOB
                | CREATE_NO_WINDOW
        );
        assert_eq!(
            WINDOWS_DETACHED_FALLBACK_FLAGS,
            CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_NO_WINDOW
        );
    }
}
