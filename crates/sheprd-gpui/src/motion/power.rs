//! Motion held still to save power. GPUI's one switch,
//! [`gpui::App::set_reduce_motion`], is on while the system asks to reduce
//! motion or `[power] still_motion` applies to the machine's power: on
//! battery or in Low Power / Power Saver mode by default. A working spinner
//! or pulse then draws once and asks for no more frames, each of which redrew
//! the window.

use crate::config::StillMotion;
use gpui::{App, Global};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::Duration;

/// How often the power source is read. Unplugging stills motion within this.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const POLL: Duration = Duration::from_secs(20);

/// What the switch follows.
#[derive(Default)]
struct Motion {
    /// The system's Reduce Motion.
    system: bool,
    policy: StillMotion,
    power: Power,
}

impl Global for Motion {}

/// The machine's power, as last read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Power {
    pub(crate) on_battery: bool,
    pub(crate) low_power: bool,
}

impl Motion {
    fn still(&self) -> bool {
        self.system
            || self
                .policy
                .applies(self.power.on_battery, self.power.low_power)
    }
}

/// Why motion stands still, most specific first, so a note can say so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Still {
    /// The system asks to reduce motion.
    System,
    /// `[power] still_motion = "always"`.
    Always,
    /// Low Power Mode or the Power Saver profile.
    LowPower,
    /// Running on battery.
    Battery,
}

impl Motion {
    fn reason(&self) -> Option<Still> {
        if self.system {
            return Some(Still::System);
        }
        if !self
            .policy
            .applies(self.power.on_battery, self.power.low_power)
        {
            return None;
        }
        Some(match self.policy {
            StillMotion::Always => Still::Always,
            _ if self.power.low_power => Still::LowPower,
            _ => Still::Battery,
        })
    }
}

/// Why motion stands still now, or `None` while it moves.
pub(crate) fn still_reason(cx: &App) -> Option<Still> {
    cx.try_global::<Motion>().and_then(Motion::reason)
}

/// Sets the system's Reduce Motion, as `system` reads it.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(crate) fn set_system(reduced: bool, cx: &mut App) {
    update(cx, |motion| motion.system = reduced);
}

/// Sets `[power] still_motion`, at start and on each config reload.
pub(crate) fn set_policy(policy: StillMotion, cx: &mut App) {
    update(cx, |motion| motion.policy = policy);
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn set_power(power: Power, cx: &mut App) {
    update(cx, |motion| motion.power = power);
}

/// Applies `change`. GPUI redraws every window when motion starts or stops;
/// a new reason while it stays still redraws them too, so a note naming the
/// reason never goes stale.
fn update(cx: &mut App, change: impl FnOnce(&mut Motion)) {
    let motion = cx.default_global::<Motion>();
    let before = motion.reason();
    change(motion);
    let (still, reason) = (motion.still(), motion.reason());
    if cx.reduce_motion() != still {
        cx.set_reduce_motion(still);
    } else if before != reason {
        cx.refresh_windows();
    }
}

/// Reads the power now and every [`POLL`] for as long as the app runs.
/// Reads macOS and Linux; elsewhere `Power::default()` (plugged in) stays
/// in effect, so `auto` never stills motion there.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn follow(cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        let initial = macos::read();
        set_power(initial, cx);
        cx.spawn(async move |cx| {
            let mut last = initial;
            loop {
                cx.background_executor().timer(POLL).await;
                let power = cx
                    .background_executor()
                    .spawn(async { macos::read() })
                    .await;
                if last != power {
                    last = power;
                    cx.update(|cx| set_power(power, cx));
                }
            }
        })
        .detach();
    }
    #[cfg(target_os = "linux")]
    {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            let mut reader = linux::Reader::new();
            let mut last = Power::default();
            loop {
                let exec = executor.clone();
                let (next_reader, power) = cx
                    .background_executor()
                    .spawn(async move {
                        let power = reader.read(&exec).await;
                        (reader, power)
                    })
                    .await;
                reader = next_reader;
                if last != power {
                    last = power;
                    cx.update(|cx| set_power(power, cx));
                }
                cx.background_executor().timer(POLL).await;
            }
        })
        .detach();
    }
}

#[cfg(target_os = "macos")]
mod macos {
    // The power source is read through IOKit's C API.
    #![allow(unsafe_code)]

    use super::Power;
    use objc2_foundation::{NSProcessInfo, NSString};
    use std::ffi::c_void;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> *const c_void;
        fn IOPSGetProvidingPowerSourceType(snapshot: *const c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
    }

    /// `kIOPMBatteryPowerKey`, what the providing source is while unplugged.
    const BATTERY: &str = "Battery Power";

    pub(super) fn read() -> Power {
        Power {
            on_battery: on_battery(),
            low_power: NSProcessInfo::processInfo().isLowPowerModeEnabled(),
        }
    }

    fn on_battery() -> bool {
        // SAFETY: the snapshot is a CF object this call owns, released
        // below; the type string belongs to it and is read before then. A
        // CFString is toll-free bridged to NSString.
        unsafe {
            let snapshot = IOPSCopyPowerSourcesInfo();
            if snapshot.is_null() {
                return false;
            }
            let kind = IOPSGetProvidingPowerSourceType(snapshot);
            let battery = !kind.is_null() && (*kind.cast::<NSString>()).to_string() == BATTERY;
            CFRelease(snapshot);
            battery
        }
    }
}

#[cfg(any(target_os = "linux", test))]
mod sysfs {
    use std::{
        fs::{self, File},
        io::Read,
        path::Path,
    };

    #[cfg(target_os = "linux")]
    pub(super) const POWER_SUPPLY_DIR: &str = "/sys/class/power_supply";
    #[cfg(target_os = "linux")]
    pub(super) const PLATFORM_PROFILE_PATH: &str = "/sys/firmware/acpi/platform_profile";

    /// Upper bound on supplies inspected under `/sys/class/power_supply`.
    const MAX_SUPPLIES: usize = 256;
    /// Upper bound on bytes read from a single sysfs attribute file.
    const MAX_ATTR_BYTES: u64 = 256;

    /// Treats the machine as on battery when a system `Battery` supply is
    /// present and no external power supply (`Mains`, `USB*`, `Wireless`,
    /// `BrickID`) reports `online == "1"`, or when any system battery reports
    /// `status == "Discharging"`.
    pub(super) fn on_battery(power_supply_dir: &Path) -> bool {
        let Ok(entries) = fs::read_dir(power_supply_dir) else {
            return false;
        };
        let mut has_battery = false;
        let mut any_external_online = false;
        let mut any_battery_discharging = false;

        for entry in entries.take(MAX_SUPPLIES) {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Some(kind) = read_trimmed(&path.join("type")) else {
                continue;
            };
            // Skip peripheral batteries (wireless mice, keyboards, controllers).
            if read_trimmed(&path.join("scope")).as_deref() == Some("Device") {
                // i18n: data
                continue;
            }
            if is_external_supply(&kind) {
                if read_trimmed(&path.join("online")).as_deref() == Some("1") {
                    any_external_online = true;
                }
            } else if kind == "Battery" {
                // i18n: data
                // Empty removable battery bays report `present == "0"`.
                if read_trimmed(&path.join("present")).as_deref() == Some("0") {
                    continue;
                }
                has_battery = true;
                if read_trimmed(&path.join("status")).as_deref() == Some("Discharging") {
                    // i18n: data
                    any_battery_discharging = true;
                }
            }
        }

        (has_battery && !any_external_online) || any_battery_discharging
    }

    fn is_external_supply(kind: &str) -> bool {
        matches!(
            kind,
            "Mains" // i18n: data
                | "USB" // i18n: data
                | "USB_DCP" // i18n: data
                | "USB_CDP" // i18n: data
                | "USB_ACA" // i18n: data
                | "USB_C" // i18n: data
                | "USB_PD" // i18n: data
                | "USB_PD_DRP" // i18n: data
                | "BrickID" // i18n: data
                | "Wireless" // i18n: data
        )
    }

    pub(super) fn platform_profile_low_power(path: &Path) -> bool {
        read_trimmed(path).as_deref() == Some("low-power")
    }

    pub(super) fn is_power_saver_profile(profile: &str) -> bool {
        profile.trim() == "power-saver"
    }

    fn read_trimmed(path: &Path) -> Option<String> {
        let file = File::open(path).ok()?;
        let mut buf = Vec::new();
        file.take(MAX_ATTR_BYTES).read_to_end(&mut buf).ok()?;
        let text = String::from_utf8(buf).ok()?;
        Some(text.trim().to_owned())
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{
        Power,
        sysfs::{
            PLATFORM_PROFILE_PATH, POWER_SUPPLY_DIR, is_power_saver_profile, on_battery,
            platform_profile_low_power,
        },
    };
    use futures_lite::future::or;
    use gpui::BackgroundExecutor;
    use oo7::zbus::{
        self,
        zvariant::{OwnedValue, Value},
    };
    use std::{future::Future, path::Path, time::Duration};

    /// Upper bound on each system D-Bus round trip so polls never stall.
    const DBUS_TIMEOUT: Duration = Duration::from_secs(2);
    const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties"; // i18n: data
    const ACTIVE_PROFILE: &str = "ActiveProfile"; // i18n: data
    const MAX_VARIANT_DEPTH: usize = 4;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ProfileService {
        UPower,
        Hadess,
    }

    impl ProfileService {
        const fn target(self) -> (&'static str, &'static str, &'static str) {
            match self {
                Self::UPower => (
                    "org.freedesktop.UPower.PowerProfiles",  // i18n: data
                    "/org/freedesktop/UPower/PowerProfiles", // i18n: data
                    "org.freedesktop.UPower.PowerProfiles",  // i18n: data
                ),
                Self::Hadess => (
                    "net.hadess.PowerProfiles",  // i18n: data
                    "/net/hadess/PowerProfiles", // i18n: data
                    "net.hadess.PowerProfiles",  // i18n: data
                ),
            }
        }
    }

    enum BusState {
        Unchecked,
        Connected {
            connection: zbus::Connection,
            service: ProfileService,
        },
        Unavailable,
    }

    /// Reads Linux battery state from sysfs and Power Saver mode from ACPI
    /// platform profile and/or the system PowerProfiles D-Bus service.
    pub(super) struct Reader {
        bus: BusState,
    }

    impl Reader {
        pub(super) fn new() -> Self {
            Self {
                bus: BusState::Unchecked,
            }
        }

        pub(super) async fn read(&mut self, executor: &BackgroundExecutor) -> Power {
            let on_battery = on_battery(Path::new(POWER_SUPPLY_DIR));
            let low_power = platform_profile_low_power(Path::new(PLATFORM_PROFILE_PATH))
                || self.dbus_power_saver(executor).await;
            Power {
                on_battery,
                low_power,
            }
        }

        async fn dbus_power_saver(&mut self, executor: &BackgroundExecutor) -> bool {
            match &self.bus {
                BusState::Unavailable => false,
                BusState::Connected {
                    connection,
                    service,
                } => match query_active_profile(connection, *service, executor).await {
                    Ok(Some(profile)) => is_power_saver_profile(&profile),
                    Ok(None) => false,
                    Err(error) => {
                        tracing::debug!(error = ?error, "PowerProfiles D-Bus query failed");
                        if is_permanent_bus_error(&error) {
                            self.bus = BusState::Unavailable;
                        }
                        false
                    }
                },
                BusState::Unchecked => {
                    let Some(Ok(connection)) =
                        with_timeout(executor, DBUS_TIMEOUT, zbus::Connection::system()).await
                    else {
                        tracing::debug!("System bus unavailable for PowerProfiles");
                        self.bus = BusState::Unavailable;
                        return false;
                    };
                    for service in [ProfileService::UPower, ProfileService::Hadess] {
                        if let Ok(Some(profile)) =
                            query_active_profile(&connection, service, executor).await
                        {
                            self.bus = BusState::Connected {
                                connection,
                                service,
                            };
                            return is_power_saver_profile(&profile);
                        }
                    }
                    tracing::debug!("PowerProfiles service unavailable on system bus");
                    self.bus = BusState::Unavailable;
                    false
                }
            }
        }
    }

    async fn query_active_profile(
        connection: &zbus::Connection,
        service: ProfileService,
        executor: &BackgroundExecutor,
    ) -> Result<Option<String>, zbus::Error> {
        let (name, path, interface) = service.target();
        let Some(reply) = with_timeout(
            executor,
            DBUS_TIMEOUT,
            connection.call_method(
                Some(name),
                path,
                Some(PROPERTIES_INTERFACE),
                "Get", // i18n: data
                &(interface, ACTIVE_PROFILE),
            ),
        )
        .await
        else {
            return Ok(None);
        };
        let value = reply?.body().deserialize::<OwnedValue>()?;
        Ok(parse_active_profile(&value))
    }

    async fn with_timeout<T>(
        executor: &BackgroundExecutor,
        limit: Duration,
        work: impl Future<Output = T>,
    ) -> Option<T> {
        let timer = executor.timer(limit);
        or(async { Some(work.await) }, async {
            timer.await;
            None
        })
        .await
    }

    fn is_permanent_bus_error(error: &zbus::Error) -> bool {
        match error {
            zbus::Error::Address(_)
            | zbus::Error::InputOutput(_)
            | zbus::Error::InterfaceNotFound => true,
            zbus::Error::FDO(fdo) => matches!(
                fdo.as_ref(),
                zbus::fdo::Error::ServiceUnknown(_)
                    | zbus::fdo::Error::NameHasNoOwner(_)
                    | zbus::fdo::Error::UnknownObject(_)
                    | zbus::fdo::Error::UnknownInterface(_)
                    | zbus::fdo::Error::UnknownProperty(_)
            ),
            zbus::Error::MethodError(name, _, _) => matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.ServiceUnknown" // i18n: data
                    | "org.freedesktop.DBus.Error.NameHasNoOwner" // i18n: data
                    | "org.freedesktop.DBus.Error.UnknownObject" // i18n: data
                    | "org.freedesktop.DBus.Error.UnknownInterface" // i18n: data
                    | "org.freedesktop.DBus.Error.UnknownProperty" // i18n: data
            ),
            _ => false,
        }
    }

    pub(super) fn parse_active_profile(value: &Value<'_>) -> Option<String> {
        let mut current = value;
        for _ in 0..MAX_VARIANT_DEPTH {
            match current {
                Value::Value(inner) => current = inner,
                _ => break,
            }
        }
        match current {
            Value::Str(profile) => Some(profile.as_str().to_owned()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
