//! Ends the vault's unlock window and hides a revealed value when the
//! operating system locks the screen, sleeps, or switches user, and when a
//! paired phone leaves the fleet (`docs/mobile-secret-vault-plan.md`,
//! Unlocking a desktop vault). Safe Rust only, and nothing here blocks the
//! UI thread: signals are awaited and commands run on background workers.
//!
//! - **Linux**: logind's `PrepareForSleep(true)`, `Session.Lock`, and a
//!   session going inactive on the system bus; the freedesktop and GNOME
//!   screensavers' `ActiveChanged(true)` on the session bus.
//! - **macOS**: `ioreg`'s console users, read while a secret is held: the
//!   screen lock flag, and this user leaving the console.
//! - **Windows**: the lock screen's `LogonUI.exe`, looked for while a
//!   secret is held.
//! - **Everywhere**: the wall clock running ahead of the monotonic clock,
//!   which stops while the machine sleeps.
// Unit tests never start the watchers; they test the readings.
#![cfg_attr(test, allow(dead_code))]

use super::service::DesktopVault;
use gpui::App;
use sheprd_credentials::vault::LockEvent;
use std::time::{Duration, Instant, SystemTime};

/// How often the clock and, while a secret is held, the system are read.
const TICK: Duration = Duration::from_secs(3);
/// How far the wall clock may run ahead of the monotonic one before the
/// gap counts as sleep.
const SLEEP_GAP: Duration = Duration::from_secs(5);

/// Starts every watcher for as long as the app runs. Called once, when the
/// production vault is installed.
pub(super) fn start(cx: &mut App) {
    #[cfg(target_os = "linux")]
    linux::start(cx);
    follow_fleet(cx);
    cx.spawn(async move |cx| {
        let mut clock = ClockJump::new(SystemTime::now(), Instant::now());
        loop {
            cx.background_executor().timer(TICK).await;
            if clock.slept(SystemTime::now(), Instant::now()) {
                cx.update(|cx| DesktopVault::on_lock_event(cx, &LockEvent::Sleep));
            }
            let holding = cx.update(|cx| {
                DesktopVault::get(cx).is_some_and(|vault| vault.holds_secret(Instant::now()))
            });
            if !holding {
                continue;
            }
            let event = cx
                .background_executor()
                .spawn(async { poll_system() })
                .await;
            if let Some(event) = event {
                cx.update(|cx| DesktopVault::on_lock_event(cx, &event));
            }
        }
    })
    .detach();
}

/// Reads the fleet's sync members again whenever the fleet's machines
/// change, so a phone that left ends the window it granted.
fn follow_fleet(cx: &mut App) {
    let mut known = machine_ids(cx);
    cx.observe_global::<crate::fleet::Fleet>(move |cx| {
        let now = machine_ids(cx);
        if now != known {
            known = now;
            DesktopVault::read_sync_source(cx);
        }
    })
    .detach();
}

fn machine_ids(cx: &App) -> Vec<String> {
    crate::fleet::Fleet::machines(cx).into_keys().collect()
}

/// Notices sleep: the wall clock keeps running while the machine sleeps,
/// the monotonic clock does not.
#[derive(Clone, Copy, Debug)]
pub(super) struct ClockJump {
    wall: SystemTime,
    mono: Instant,
}

impl ClockJump {
    pub(super) fn new(wall: SystemTime, mono: Instant) -> Self {
        Self { wall, mono }
    }

    /// True when the wall clock ran more than [`SLEEP_GAP`] ahead of the
    /// monotonic clock since the last reading.
    pub(super) fn slept(&mut self, wall: SystemTime, mono: Instant) -> bool {
        let walled = wall.duration_since(self.wall).unwrap_or_default();
        let ran = mono.saturating_duration_since(self.mono);
        self.wall = wall;
        self.mono = mono;
        walled > ran + SLEEP_GAP
    }
}

/// The platform's lock state, read once. Blocking: runs a command.
fn poll_system() -> Option<LockEvent> {
    #[cfg(target_os = "macos")]
    {
        let output = sheprd_client::new_command("/usr/sbin/ioreg")
            .args(["-n", "Root", "-d1"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        let uid = rustix::process::getuid().as_raw();
        console_event(&String::from_utf8_lossy(&output.stdout), uid)
    }
    #[cfg(windows)]
    {
        let output = sheprd_client::new_command("tasklist")
            .args(["/FI", "IMAGENAME eq LogonUI.exe", "/NH", "/FO", "CSV"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        logon_ui_event(&String::from_utf8_lossy(&output.stdout))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}

/// Reads `ioreg -n Root -d1`'s `IOConsoleUsers` for the user `uid`: a
/// locked screen, or the user off the console after a switch.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn console_event(ioreg: &str, uid: u32) -> Option<LockEvent> {
    let line = ioreg
        .lines()
        .find(|line| line.contains("\"IOConsoleUsers\""))?;
    let user = format!("\"kCGSSessionUserIDKey\"={uid}");
    let session = line.split('}').find(|session| {
        session
            .split(',')
            .any(|field| field.trim_start_matches(['{', '(', ' ']) == user)
    })?;
    if session.contains("\"CGSSessionScreenIsLocked\"=Yes") {
        Some(LockEvent::ScreenLocked)
    } else if session.contains("\"kCGSSessionOnConsoleKey\"=No") {
        Some(LockEvent::UserSwitched)
    } else {
        None
    }
}

/// Reads `tasklist`'s CSV: the lock screen's process runs while Windows is
/// locked or switching user.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn logon_ui_event(tasklist: &str) -> Option<LockEvent> {
    tasklist
        .lines()
        .any(|line| line.trim_start().starts_with("\"LogonUI.exe\""))
        .then_some(LockEvent::ScreenLocked)
}

/// Which lock signal a D-Bus watcher heard. Kept apart from D-Bus so the
/// mapping tests on every platform.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Signal {
    /// logind `Manager.PrepareForSleep(start)`.
    PrepareForSleep(bool),
    /// logind `Session.Lock`.
    SessionLock,
    /// A logind session's `Active` property changed.
    SessionActive(bool),
    /// A screensaver's `ActiveChanged(active)`.
    ScreenSaver(bool),
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn signal_event(signal: Signal) -> Option<LockEvent> {
    match signal {
        Signal::PrepareForSleep(true) => Some(LockEvent::Sleep),
        Signal::SessionLock | Signal::ScreenSaver(true) => Some(LockEvent::ScreenLocked),
        Signal::SessionActive(false) => Some(LockEvent::UserSwitched),
        Signal::PrepareForSleep(false)
        | Signal::SessionActive(true)
        | Signal::ScreenSaver(false) => None,
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Signal, signal_event};
    use crate::vault::service::DesktopVault;
    use futures_lite::{StreamExt as _, future::or};
    use gpui::{App, BackgroundExecutor};
    use oo7::zbus::{
        self, MatchRule, Message, MessageStream,
        message::Type,
        zvariant::{OwnedValue, Value},
    };
    use std::{collections::HashMap, time::Duration};

    /// Upper bound on connecting and subscribing.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
    /// Signals waiting to be read; older ones are dropped.
    const QUEUED: usize = 8;
    const LOGIN: &str = "org.freedesktop.login1"; // i18n: data
    const SESSION: &str = "org.freedesktop.login1.Session"; // i18n: data
    const PROPERTIES: &str = "org.freedesktop.DBus.Properties"; // i18n: data

    #[derive(Clone, Copy)]
    enum Bus {
        System,
        Session,
    }

    /// One signal to follow and how to read it.
    #[derive(Clone, Copy)]
    struct Watch {
        bus: Bus,
        interface: &'static str,
        member: &'static str,
        read: fn(&Message) -> Option<Signal>,
    }

    const WATCHES: [Watch; 5] = [
        Watch {
            bus: Bus::System,
            interface: "org.freedesktop.login1.Manager", // i18n: data
            member: "PrepareForSleep",                   // i18n: data
            read: |message| {
                message
                    .body()
                    .deserialize::<bool>()
                    .ok()
                    .map(Signal::PrepareForSleep)
            },
        },
        Watch {
            bus: Bus::System,
            interface: SESSION,
            member: "Lock", // i18n: data
            read: |_| Some(Signal::SessionLock),
        },
        Watch {
            bus: Bus::System,
            interface: PROPERTIES,
            member: "PropertiesChanged", // i18n: data
            read: session_active,
        },
        Watch {
            bus: Bus::Session,
            interface: "org.freedesktop.ScreenSaver", // i18n: data
            member: "ActiveChanged",                  // i18n: data
            read: |message| {
                message
                    .body()
                    .deserialize::<bool>()
                    .ok()
                    .map(Signal::ScreenSaver)
            },
        },
        Watch {
            bus: Bus::Session,
            interface: "org.gnome.ScreenSaver", // i18n: data
            member: "ActiveChanged",            // i18n: data
            read: |message| {
                message
                    .body()
                    .deserialize::<bool>()
                    .ok()
                    .map(Signal::ScreenSaver)
            },
        },
    ];

    /// A logind session's `Active` in a `PropertiesChanged` signal.
    fn session_active(message: &Message) -> Option<Signal> {
        let (interface, changed, _) = message
            .body()
            .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
            .ok()?;
        if interface != SESSION {
            return None;
        }
        match changed.get("Active").map(|value| &**value) {
            Some(Value::Bool(active)) => Some(Signal::SessionActive(*active)),
            _ => None,
        }
    }

    struct Subscription {
        _connection: zbus::Connection,
        stream: MessageStream,
        read: fn(&Message) -> Option<Signal>,
    }

    impl Subscription {
        async fn open(watch: Watch, executor: &BackgroundExecutor) -> Option<Self> {
            let connect = async {
                let connection = match watch.bus {
                    Bus::System => zbus::Connection::system().await?,
                    Bus::Session => zbus::Connection::session().await?,
                };
                let mut rule = MatchRule::builder()
                    .msg_type(Type::Signal)
                    .interface(watch.interface)?
                    .member(watch.member)?;
                if watch.interface == PROPERTIES {
                    rule = rule.sender(LOGIN)?;
                }
                let stream =
                    MessageStream::for_match_rule(rule.build(), &connection, Some(QUEUED)).await?;
                Ok::<_, zbus::Error>((connection, stream))
            };
            let timer = executor.timer(CONNECT_TIMEOUT);
            let opened = or(async { Some(connect.await) }, async {
                timer.await;
                None
            })
            .await;
            match opened {
                Some(Ok((connection, stream))) => Some(Self {
                    _connection: connection,
                    stream,
                    read: watch.read,
                }),
                Some(Err(error)) => {
                    tracing::debug!(%error, member = watch.member, "vault lock signal unavailable");
                    None
                }
                None => None,
            }
        }

        /// The next lock signal; `None` once the bus closes.
        async fn next(&mut self) -> Option<Signal> {
            while let Some(message) = self.stream.next().await {
                if let Ok(message) = message
                    && let Some(signal) = (self.read)(&message)
                {
                    return Some(signal);
                }
            }
            None
        }
    }

    pub(super) fn start(cx: &mut App) {
        for watch in WATCHES {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |cx| {
                let Some(mut subscription) = cx
                    .background_executor()
                    .spawn(async move { Subscription::open(watch, &executor).await })
                    .await
                else {
                    return;
                };
                loop {
                    let (next, signal) = cx
                        .background_executor()
                        .spawn(async move {
                            let signal = subscription.next().await;
                            (subscription, signal)
                        })
                        .await;
                    subscription = next;
                    let Some(signal) = signal else {
                        return;
                    };
                    if let Some(event) = signal_event(signal) {
                        cx.update(|cx| DesktopVault::on_lock_event(cx, &event));
                    }
                }
            })
            .detach();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{ClockJump, Signal, console_event, logon_ui_event, signal_event};
    use sheprd_credentials::vault::LockEvent;
    use std::time::{Duration, Instant, SystemTime};

    #[test]
    fn a_wall_clock_jump_reads_as_sleep() {
        let (wall, mono) = (SystemTime::now(), Instant::now());
        let mut clock = ClockJump::new(wall, mono);
        let tick = Duration::from_secs(3);
        assert!(!clock.slept(wall + tick, mono + tick));
        // An hour asleep: the monotonic clock moved one tick.
        assert!(clock.slept(wall + tick + Duration::from_secs(3600), mono + tick + tick));
        // A wall clock set back is not sleep.
        assert!(!clock.slept(wall, mono + tick * 3));
    }

    #[test]
    fn dbus_signals_map_to_lock_events() {
        assert_eq!(
            signal_event(Signal::PrepareForSleep(true)),
            Some(LockEvent::Sleep)
        );
        assert_eq!(signal_event(Signal::PrepareForSleep(false)), None);
        assert_eq!(
            signal_event(Signal::SessionLock),
            Some(LockEvent::ScreenLocked)
        );
        assert_eq!(
            signal_event(Signal::ScreenSaver(true)),
            Some(LockEvent::ScreenLocked)
        );
        assert_eq!(signal_event(Signal::ScreenSaver(false)), None);
        assert_eq!(
            signal_event(Signal::SessionActive(false)),
            Some(LockEvent::UserSwitched)
        );
        assert_eq!(signal_event(Signal::SessionActive(true)), None);
    }

    #[test]
    fn macos_console_users_show_lock_and_switch() {
        let ioreg = |locked: &str, console: &str| {
            format!(
                "+-o Root  <class IORegistryEntry>\n    {{\n      \"IOConsoleUsers\" = \
                 ({{\"kCGSSessionOnConsoleKey\"=Yes,\"kCGSSessionUserIDKey\"=502}},\
                 {{\"kCGSSessionOnConsoleKey\"={console},\"kCGSSessionUserIDKey\"=501,\
                 \"CGSSessionScreenIsLocked\"={locked}}})\n    }}"
            )
        };
        assert_eq!(console_event(&ioreg("No", "Yes"), 501), None);
        assert_eq!(
            console_event(&ioreg("Yes", "Yes"), 501),
            Some(LockEvent::ScreenLocked)
        );
        assert_eq!(
            console_event(&ioreg("No", "No"), 501),
            Some(LockEvent::UserSwitched)
        );
        // Another user's session says nothing about this one.
        assert_eq!(console_event(&ioreg("Yes", "No"), 502), None);
        assert_eq!(console_event("no console users", 501), None);
    }

    #[test]
    fn windows_lock_screen_process_reads_as_lock() {
        let running = "\"LogonUI.exe\",\"1234\",\"Console\",\"1\",\"20,000 K\"\r\n";
        assert_eq!(logon_ui_event(running), Some(LockEvent::ScreenLocked));
        let none = "INFO: No tasks are running which match the specified criteria.\r\n";
        assert_eq!(logon_ui_event(none), None);
    }
}
