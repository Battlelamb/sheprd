//! [`ShellLink`]: a host reached through a shell, as SSH, WSL, and this
//! machine are. An operation runs `sheprd-remote-control call NAME` there,
//! with its request on standard input and the reply on standard output.

use super::{CallLimits, Error, Link, Via, valid_name};
use crate::{
    RemoteHost, ScriptHost, ScriptLimits, SshLane, run_script, run_script_command, shell_quote,
};
use std::{path::PathBuf, sync::atomic::AtomicBool};

/// Set `program` to the first remote-control executable on PATH, in the
/// user install, or in a Mac app bundle. A capability-specific search
/// checks every PATH entry because an older user install can shadow the
/// system package. Probe help with closed stdin before sending any request.
#[macro_export]
macro_rules! find_remote_control {
    () => {
        concat!(
            // i18n: data
            r#"program=$(command -v sheprd-remote-control || command -v herdr-remote-control || true)
for candidate in "#,
            $crate::find_remote_control!(@installed),
            r#"; do
  [ -n "$program" ] && [ -x "$program" ] && break
  program=$candidate
done
"#
        )
    };
    (@installed) => {
        // i18n: data
        r#""$HOME/.local/bin/sheprd-remote-control" "$HOME/.local/bin/herdr-remote-control" "$HOME/Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control" /Applications/Sheprd.app/Contents/MacOS/sheprd-remote-control "$HOME/Applications/Herdr.app/Contents/MacOS/herdr-remote-control" /Applications/Herdr.app/Contents/MacOS/herdr-remote-control"#
    };
    ($capability:literal) => {
        concat!(
            // i18n: data
            r#"find_capable() {
  supports() {
    [ -f "$1" ] && [ -x "$1" ] || return 0
    case "$("$1" --help </dev/null 2>&1 || true)" in
      *'"#,
            $capability,
            r#"'*) printf '%s' "$1"; exit 0 ;;
    esac
  }
  set -f
  IFS=:
  for name in sheprd-remote-control herdr-remote-control; do
    for dir in $PATH; do
      case "$dir" in /*) supports "$dir/$name" ;; esac
    done
  done
  for candidate in "#,
            $crate::find_remote_control!(@installed),
            r#"; do
    supports "$candidate"
  done
}
program=$(find_capable)
"#
        )
    };
}

/// The exit status the call script uses when the host has no
/// `sheprd-remote-control`: `sh`'s own "command not found".
const MISSING: i32 = 127;
/// The exit status of a `sheprd-remote-control` that refuses its command
/// line: one older than the `call` verb. A build with `call` always exits 0
/// once the call ran, with the answer or the refusal in its reply.
const TOO_OLD: i32 = 2;

/// A host reached through a shell.
#[derive(Clone, Debug)]
pub struct ShellLink {
    host: Option<RemoteHost>,
    /// A fixed `sheprd-remote-control`, instead of finding the host's.
    program: Option<PathBuf>,
}

impl ShellLink {
    /// This machine.
    pub fn local() -> Self {
        Self {
            host: None,
            program: None,
        }
    }

    /// An SSH host or WSL distribution.
    pub fn remote(host: RemoteHost) -> Self {
        Self {
            host: Some(host),
            program: None,
        }
    }

    /// Runs `program` as the host's `sheprd-remote-control`: for tests, and
    /// for a caller that already knows where it is.
    pub fn with_program(mut self, program: PathBuf) -> Self {
        self.program = Some(program);
        self
    }

    fn script(&self, name: &str) -> String {
        let find = match &self.program {
            Some(program) => format!("program={}\n", shell_quote(&program.to_string_lossy())),
            None => crate::find_remote_control!().to_owned(),
        };
        format!(
            "{find}[ -x \"$program\" ] || exit {MISSING}\nexec \"$program\" call {}\n",
            shell_quote(name)
        )
    }
}

impl Link for ShellLink {
    fn via(&self) -> Via {
        match &self.host {
            None => Via::Local,
            Some(RemoteHost::Ssh(target)) => Via::Ssh(target.clone()),
            Some(RemoteHost::Wsl(distro)) => Via::Wsl(distro.clone()),
        }
    }

    fn call_raw(&self, name: &str, request: &[u8], limits: CallLimits) -> Result<Vec<u8>, Error> {
        if !valid_name(name) {
            return Err(Error::Name);
        }
        let mut reply = Vec::new();
        let limits = ScriptLimits {
            output: limits.output,
            idle: limits.idle,
        };
        let cancelled = AtomicBool::new(false);
        let ran = match (&self.host, local_command(self.program.as_deref(), name)) {
            // This machine runs the program itself: Windows has no `/bin/sh`.
            (None, Some(command)) => {
                run_script_command(command, request, &mut reply, limits, &cancelled)
            }
            (host, _) => {
                let host = match host {
                    None => ScriptHost::Local,
                    Some(RemoteHost::Ssh(target)) => ScriptHost::Ssh(target, SshLane::Quick),
                    Some(RemoteHost::Wsl(distro)) => ScriptHost::Wsl(distro),
                };
                run_script(
                    host,
                    &self.script(name),
                    request,
                    &mut reply,
                    limits,
                    &cancelled,
                )
            }
        };
        match ran {
            Ok(_) => Ok(reply),
            // Even a partial reply means a write may have started. Only
            // interpret a shell exit as a missing program before any reply.
            Err(crate::Error::ScriptExit { status, .. })
                if status.code() == Some(MISSING) && reply.is_empty() =>
            {
                Err(Error::NoRemoteControl)
            }
            Err(crate::Error::ScriptSpawn(error))
                if error.kind() == std::io::ErrorKind::NotFound =>
            {
                Err(Error::NoRemoteControl)
            }
            Err(crate::Error::ScriptExit { status, .. })
                if status.code() == Some(TOO_OLD) && reply.is_empty() =>
            {
                Err(Error::TooOld)
            }
            Err(error) => Err(error.into()),
        }
    }
}

/// The command that runs this machine's `sheprd-remote-control call NAME`
/// without a shell, where one is needed: on Windows, which has no
/// `/bin/sh`, from `program` or `PATH`. Elsewhere the shell finds the
/// program in the places Sheprd installs it, so this is `None`.
fn local_command(program: Option<&std::path::Path>, name: &str) -> Option<std::process::Command> {
    if !cfg!(windows) {
        return None;
    }
    let mut command = crate::new_command(program.map_or_else(
        || std::ffi::OsStr::new("sheprd-remote-control"),
        |path| path.as_os_str(),
    ));
    command.args(["call", name]);
    Some(command)
}
