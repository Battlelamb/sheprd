//! Restarting a remote machine's `sheprd-remote-control` daemon or
//! `sheprd-relay-agent` service over SSH from Settings > Fleet.

use super::{Error, Fleet, Machine, Standing, agent};
use crate::teleport::Host;
use gpui::App;
use sheprd_client::{ConnectTarget, ScriptLimits, relay_host, shell_quote};
use sheprd_remote_control::app::service::{LABEL as REMOTE_LABEL, UNIT as REMOTE_UNIT};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const OUTPUT: u64 = 4 * 1024;
const IDLE: Duration = Duration::from_secs(20);
const POLL_IDLE: Duration = Duration::from_secs(15);
const RELAY_SETTLE: Duration = Duration::from_secs(2);
const RELAY_POLL_INTERVAL: Duration = Duration::from_secs(2);
const RELAY_VERIFY_TIMEOUT: Duration = Duration::from_secs(45);
const CANCEL_STEP: Duration = Duration::from_millis(100);
const STATE_DIR_PREFIX: &str = "sheprd-restart.";

/// Which user service to restart on a remote machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Service {
    RemoteControl,
    RelayAgent,
}

/// The service a machine with `standing` runs, if one can be restarted from
/// Settings > Fleet.
pub(crate) fn service_for(standing: Standing) -> Option<Service> {
    match standing {
        Standing::Agent => Some(Service::RelayAgent),
        Standing::Member | Standing::Outside | Standing::Elsewhere | Standing::Failed => {
            Some(Service::RemoteControl)
        }
        Standing::NoDaemon | Standing::Unchecked | Standing::Removed | Standing::Unknown => None,
    }
}

/// The shell script that restarts `service` on macOS (launchd) or Linux
/// (systemd user unit).
pub(crate) fn script(service: Service) -> String {
    let (label, unit) = match service {
        Service::RemoteControl => (REMOTE_LABEL, REMOTE_UNIT),
        Service::RelayAgent => (agent::LABEL, agent::UNIT),
    };
    let domain = agent::LAUNCHD_DOMAIN;
    format!(
        // i18n: data
        r#"case "$(uname -s)" in
Darwin)
{domain}  plist="$HOME/Library/LaunchAgents/{label}.plist"
  job="$domain/{label}"
  if launchctl print "$job" >/dev/null 2>&1; then
    launchctl kickstart -k "$job" >&2
  elif [ -f "$plist" ]; then
    tries=0
    until launchctl bootstrap "$domain" "$plist" 2>/dev/null; do
      tries=$((tries + 1))
      if [ "$tries" -ge 10 ]; then launchctl bootstrap "$domain" "$plist" >&2; exit 1; fi
      sleep 1
    done
    launchctl kickstart -k "$job" >&2
  else
    echo "service {label} is not installed on this host" >&2
    exit 1
  fi
  ;;
*)
  systemctl --user daemon-reload >&2 || true
  systemctl --user restart {unit} >&2
  ;;
esac
"#
    )
}

/// Whether restarting `service` on `target` may drop the SSH tunnel carrying
/// the restart command (any target its daemon tunnels, through a relay or
/// directly, or restarting the relay agent itself).
pub(crate) fn needs_detached(target: &ConnectTarget, service: Service) -> bool {
    let relay_route = matches!(
        target,
        ConnectTarget::Ssh { target, .. } if relay_host::is_tunneled_target(target)
    );
    relay_route || service == Service::RelayAgent
}

/// Schedules `script(service)` outside the SSH session so restarting a service
/// that carries the SSH tunnel does not kill the restart or fail the command
/// before it returns. Prints the private state directory path on stdout.
pub(crate) fn schedule_script(service: Service) -> String {
    let body = script(service);
    format!(
        // i18n: data
        r#"umask 077
tmp="${{TMPDIR:-/tmp}}"
tmp="${{tmp%/}}"
dir=$(mktemp -d "${{tmp:-/tmp}}/{STATE_DIR_PREFIX}XXXXXX") || exit 1
chmod 700 "$dir"
cat <<'SHEPRD_RESTART_EOF' >"$dir/run.sh"
dir="$1"
sleep 1
(
{body}) >"$dir/err" 2>&1
rc=$?
printf '%s\n' "$rc" >"$dir/status.part"
mv -f "$dir/status.part" "$dir/status"
rm -f "$dir/run.sh"
SHEPRD_RESTART_EOF
if [ "$(uname -s)" != Darwin ] && command -v systemd-run >/dev/null 2>&1 && systemd-run --user --no-block --collect --quiet sh "$dir/run.sh" "$dir" </dev/null >/dev/null 2>&1; then
  :
else
  nohup sh "$dir/run.sh" "$dir" </dev/null >/dev/null 2>&1 &
fi
printf '%s\n' "$dir"
"#
    )
}

/// Checks that `raw` is a clean absolute `sheprd-restart.*` temp directory path
/// returned by [`schedule_script`] before passing it back to [`poll_script`].
pub(crate) fn valid_state_dir(raw: &str) -> Option<&str> {
    let path = raw.trim();
    if path.is_empty() || path.len() > 256 || !path.starts_with('/') {
        return None;
    }
    if path.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let mut parts = path.rsplit('/');
    let leaf = parts.next()?;
    if !leaf.starts_with(STATE_DIR_PREFIX)
        || leaf.len() <= STATE_DIR_PREFIX.len()
        || !leaf
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    if parts.any(|segment| segment == "..") {
        return None;
    }
    Some(path)
}

/// Polls the state directory created by [`schedule_script`], removing it once a
/// terminal result is read. Exits 0 and reports `pending`, `ok`, or `failed`
/// (with bounded stderr on subsequent lines) on stdout so transport disconnects
/// remain distinguishable from service restart errors.
pub(crate) fn poll_script(dir: &str) -> String {
    let quoted = shell_quote(dir);
    format!(
        // i18n: data
        r#"dir={quoted}
if [ ! -f "$dir/status" ]; then
  if [ -d "$dir" ]; then
    printf 'pending\n'
    exit 0
  fi
  printf 'failed\nrestart state disappeared before reporting a result\n'
  exit 0
fi
rc=$(cat "$dir/status" 2>/dev/null || printf '1')
err=$(head -c 2048 "$dir/err" 2>/dev/null || true)
rm -rf "$dir"
case "$rc" in
  0) printf 'ok\n' ;;
  *)
    printf 'failed\n'
    [ -n "$err" ] && printf '%s\n' "$err"
    ;;
esac
"#
    )
}

#[derive(Debug, Eq, PartialEq)]
enum Poll {
    Ok,
    Pending,
    Failed(String),
}

fn parse_poll(bytes: &[u8]) -> Poll {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    match lines.next().map(str::trim) {
        Some("ok") => Poll::Ok,
        Some("pending") => Poll::Pending,
        Some("failed") => {
            let detail = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
            Poll::Failed(if detail.is_empty() {
                "service restart exited with an error".to_owned()
            } else {
                detail
            })
        }
        other => Poll::Failed(format!(
            "unexpected restart status: {}",
            other.unwrap_or("<empty>")
        )),
    }
}

fn sleep_checked(duration: Duration, cancelled: &AtomicBool) -> bool {
    let start = Instant::now();
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return false;
        }
        let Some(remaining) = duration.checked_sub(start.elapsed()) else {
            return true;
        };
        if remaining.is_zero() {
            return true;
        }
        thread::sleep(remaining.min(CANCEL_STEP));
    }
}

pub(super) fn run_detached_with(
    service: Service,
    cancelled: &AtomicBool,
    mut exec: impl FnMut(&str, Duration) -> Result<Vec<u8>, sheprd_client::Error>,
    mut sleep: impl FnMut(Duration) -> bool,
    mut timed_out: impl FnMut() -> bool,
) -> Result<(), Error> {
    let scheduled = exec(&schedule_script(service), IDLE).map_err(Error::Run)?;
    let raw = String::from_utf8_lossy(&scheduled);
    let Some(dir) = valid_state_dir(&raw) else {
        return Err(Error::Restart(
            "host did not report a restart state directory".into(),
        ));
    };
    let poll = poll_script(dir);
    if !sleep(RELAY_SETTLE) {
        return Err(Error::Restart("restart cancelled".into()));
    }
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::Restart("restart cancelled".into()));
        }
        let transport_error = match exec(&poll, POLL_IDLE) {
            Ok(bytes) => match parse_poll(&bytes) {
                Poll::Ok => return Ok(()),
                Poll::Pending => None,
                Poll::Failed(detail) => return Err(Error::Restart(detail)),
            },
            Err(error) => Some(error),
        };
        if timed_out() {
            return match transport_error {
                Some(error) => Err(Error::Run(error)),
                None => Err(Error::Restart(
                    "timed out waiting for service restart result".into(),
                )),
            };
        }
        if !sleep(RELAY_POLL_INTERVAL) {
            return Err(Error::Restart("restart cancelled".into()));
        }
    }
}

/// Runs the restart script on `target` over SSH. Blocking: call off the UI
/// thread.
pub(crate) fn run(
    target: &ConnectTarget,
    service: Service,
    cancelled: &AtomicBool,
) -> Result<(), Error> {
    let host = Host::new(target).map_err(|_| Error::Unsupported)?;
    let exec = |command: &str, idle: Duration| -> Result<Vec<u8>, sheprd_client::Error> {
        let mut output = Vec::new();
        host.stream(
            command,
            &[][..],
            &mut output,
            ScriptLimits {
                output: OUTPUT,
                idle,
            },
            cancelled,
        )?;
        Ok(output)
    };
    if needs_detached(target, service) {
        let start = Instant::now();
        return run_detached_with(
            service,
            cancelled,
            exec,
            |duration| sleep_checked(duration, cancelled),
            || start.elapsed() >= RELAY_VERIFY_TIMEOUT,
        );
    }
    exec(&script(service), IDLE).map(drop).map_err(Error::Run)
}

/// Blocking restart runner signature, injectable in tests.
pub(crate) type Runner = fn(&ConnectTarget, Service, &AtomicBool) -> Result<(), Error>;

/// Restarts each `(id, machine, service)` in `targets`. All targets enter the
/// acting state synchronously before any SSH work runs.
pub(crate) fn restart_all(
    cx: &mut App,
    targets: Vec<(String, Machine, Service)>,
    done: impl FnOnce(Option<String>, &mut App) + 'static,
) {
    restart_all_with(cx, targets, run, done);
}

pub(crate) fn restart_all_with(
    cx: &mut App,
    targets: Vec<(String, Machine, Service)>,
    runner: Runner,
    done: impl FnOnce(Option<String>, &mut App) + 'static,
) {
    let active: Vec<(String, Machine, Service)> = targets
        .into_iter()
        .filter(|(id, _, _)| !Fleet::acting(cx, id))
        .collect();
    if active.is_empty() {
        done(None, cx);
        return;
    }
    for (id, _, _) in &active {
        Fleet::set_acting(cx, id, true);
    }
    let count = active.len();
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let mut first_failure: Option<String> = None;
        for (id, machine, service) in active {
            let target = machine.target.clone();
            let result = executor
                .spawn(async move { runner(&target, service, &AtomicBool::new(false)) })
                .await;
            let error = result.err().map(|error| {
                if count > 1 {
                    format!("{}: {error}", machine.label)
                } else {
                    error.to_string()
                }
            });
            if first_failure.is_none() {
                first_failure = error;
            }
            cx.update(|cx| {
                Fleet::set_acting(cx, &id, false);
                Fleet::resync_machine(cx, &id);
            });
        }
        cx.update(|cx| {
            Fleet::refresh(cx);
            done(first_failure, cx);
        });
    })
    .detach();
}
