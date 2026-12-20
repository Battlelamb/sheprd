//! What a machine is given: its CPUs, memory, and display. They take effect
//! when it next boots, as a saved machine can only resume as it was saved.

use super::{Error, MAX_DISPLAY_SIDE, Result};
use serde::{Deserialize, Serialize};
use sheprd_control_protocol::protocol::tabs::GuestOs;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fmt, ops::RangeInclusive, str::FromStr};

/// User-configured `[machine] max_active` cap (`0` means unset / automatic).
#[cfg(target_os = "linux")]
static CONFIGURED_MAX_ACTIVE: AtomicU32 = AtomicU32::new(0);

/// Updates the process-wide `[machine] max_active` cap from loaded config.
#[cfg(target_os = "linux")]
pub fn set_max_active(cap: Option<u32>) {
    CONFIGURED_MAX_ACTIVE.store(cap.unwrap_or(0), Ordering::Relaxed);
}

/// Returns the user-configured `[machine] max_active` cap, if set.
#[cfg(target_os = "linux")]
pub fn configured_max_active() -> Option<u32> {
    match CONFIGURED_MAX_ACTIVE.load(Ordering::Relaxed) {
        0 => None,
        cap => Some(cap),
    }
}

/// Minimum vCPUs a virtual machine takes.
const MIN_CPUS: u16 = 2;
/// Minimum memory for macOS and Windows guests.
const MIN_MEMORY_GIB: u16 = 4;
/// Minimum memory for Linux and custom guests.
const MIN_LINUX_MEMORY_GIB: u16 = 2;
/// Left to the host, so a machine cannot starve the app showing it.
const HOST_MEMORY_GIB: u16 = 4;
/// Default memory footprint assumed per active VM when computing resource-based
/// slot limits on Linux KVM.
#[cfg(any(target_os = "linux", test))]
const DEFAULT_KVM_SLOT_MEMORY_GIB: u16 = 4;
/// Upper safety ceiling for Linux KVM slot reporting.
#[cfg(any(target_os = "linux", test))]
const MAX_KVM_SLOTS: u32 = 32;
const MIN_DISPLAY_SIDE: u16 = 640;

/// How large the guest's screen is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Display {
    /// The screen follows the tab's size.
    #[default]
    Fit,
    /// A fixed size in pixels, which the tab scales to fit.
    Fixed { width: u16, height: u16 },
}

impl Display {
    /// The fixed sizes offered beside [`Self::Fit`].
    pub const PRESETS: [Self; 3] = [
        Self::Fixed {
            width: 1920,
            height: 1200,
        },
        Self::Fixed {
            width: 2560,
            height: 1600,
        },
        Self::Fixed {
            width: 3024,
            height: 1964,
        },
    ];
}

impl fmt::Display for Display {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fit => formatter.write_str("fit"),
            Self::Fixed { width, height } => write!(formatter, "{width}x{height}"),
        }
    }
}

impl FromStr for Display {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        if text == "fit" {
            return Ok(Self::Fit);
        }
        let (width, height) = text.split_once('x').ok_or(Error::InvalidDisplay)?;
        let side = |text: &str| {
            text.parse::<u16>()
                .ok()
                .filter(|side| (MIN_DISPLAY_SIDE..=MAX_DISPLAY_SIDE).contains(side))
                .ok_or(Error::InvalidDisplay)
        };
        Ok(Self::Fixed {
            width: side(width)?,
            height: side(height)?,
        })
    }
}

impl TryFrom<String> for Display {
    type Error = Error;

    fn try_from(text: String) -> Result<Self> {
        text.parse()
    }
}

impl From<Display> for String {
    fn from(display: Display) -> Self {
        display.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub cpus: u16,
    pub memory_gib: u16,
    pub display: Display,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cpus: 4,
            memory_gib: 8,
            display: Display::Fit,
        }
    }
}

/// The fields of [`Settings`] someone changed. It is laid over what is on disk
/// when it is written, so a change made meanwhile to another field, from the
/// command line or another window, is kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    pub cpus: Option<u16>,
    pub display: Option<Display>,
    pub memory_gib: Option<u16>,
}

impl Patch {
    /// This patch, then `later` over it.
    pub fn then(self, later: Self) -> Self {
        Self {
            cpus: later.cpus.or(self.cpus),
            display: later.display.or(self.display),
            memory_gib: later.memory_gib.or(self.memory_gib),
        }
    }

    /// `settings` with what this patch changes.
    pub fn apply(self, settings: Settings) -> Settings {
        Settings {
            cpus: self.cpus.unwrap_or(settings.cpus),
            display: self.display.unwrap_or(settings.display),
            memory_gib: self.memory_gib.unwrap_or(settings.memory_gib),
        }
    }
}

/// What this Mac can give a machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub cpus: RangeInclusive<u16>,
    pub memory_gib: RangeInclusive<u16>,
}

impl Limits {
    /// The limits of a host with `cpus` cores and `memory_bytes` of memory.
    pub fn of(cpus: usize, memory_bytes: u64) -> Self {
        Self::of_with_min_memory(cpus, memory_bytes, MIN_MEMORY_GIB)
    }

    /// Guest-aware limits of a host with `cpus` cores and `memory_bytes` of memory.
    pub fn of_for_guest(cpus: usize, memory_bytes: u64, os: GuestOs) -> Self {
        let min_memory = match os {
            GuestOs::Linux | GuestOs::Custom => MIN_LINUX_MEMORY_GIB,
            GuestOs::Macos | GuestOs::Windows => MIN_MEMORY_GIB,
        };
        Self::of_with_min_memory(cpus, memory_bytes, min_memory)
    }

    fn of_with_min_memory(cpus: usize, memory_bytes: u64, min_memory: u16) -> Self {
        let gib = u16::try_from(memory_bytes >> 30).unwrap_or(u16::MAX);
        let cpus = u16::try_from(cpus).unwrap_or(u16::MAX);
        Self {
            cpus: MIN_CPUS..=cpus.max(MIN_CPUS),
            memory_gib: min_memory..=gib.saturating_sub(HOST_MEMORY_GIB).max(min_memory),
        }
    }

    /// The limits of this host computer.
    pub fn host() -> Self {
        let (cpus, memory_bytes) = host_resources();
        Self::of(cpus, memory_bytes)
    }

    /// Guest-aware limits of this host computer.
    pub fn host_for_guest(os: GuestOs) -> Self {
        let (cpus, memory_bytes) = host_resources();
        Self::of_for_guest(cpus, memory_bytes, os)
    }

    /// Resource-based simultaneous VM limit for Linux KVM hosts (no 2-VM cap).
    ///
    /// Computed from usable host memory (`total - HOST_MEMORY_GIB`) divided by
    /// `DEFAULT_KVM_SLOT_MEMORY_GIB`, clamped to `[1, MAX_KVM_SLOTS]`, and
    /// bounded by `configured_cap` when the user sets `[machine] max_active`.
    #[cfg(any(target_os = "linux", test))]
    pub fn kvm_slot_limit(memory_bytes: u64, configured_cap: Option<u32>) -> u32 {
        let total_gib = u32::try_from(memory_bytes >> 30).unwrap_or(u32::MAX);
        let usable_gib = total_gib.saturating_sub(u32::from(HOST_MEMORY_GIB));
        let by_memory =
            (usable_gib / u32::from(DEFAULT_KVM_SLOT_MEMORY_GIB)).clamp(1, MAX_KVM_SLOTS);
        match configured_cap {
            Some(cap) => cap.clamp(1, MAX_KVM_SLOTS),
            None => by_memory,
        }
    }

    /// Host KVM slot limit using this machine's physical RAM and optional cap.
    #[cfg(target_os = "linux")]
    pub fn host_kvm_slot_limit(configured_cap: Option<u32>) -> u32 {
        let (_, memory_bytes) = host_resources();
        Self::kvm_slot_limit(memory_bytes, configured_cap)
    }

    /// Checks whether starting a guest requesting `requested_gib` on top of
    /// `allocated_gib` already committed to active guests fits within host RAM
    /// (leaving [`HOST_MEMORY_GIB`] for the host OS and Sheprd UI).
    #[cfg(any(target_os = "linux", test))]
    pub fn check_memory_budget(
        host_memory_bytes: u64,
        allocated_gib: u32,
        requested_gib: u16,
    ) -> Result<()> {
        let total_gib = u32::try_from(host_memory_bytes >> 30).unwrap_or(u32::MAX);
        let usable_gib = total_gib.saturating_sub(u32::from(HOST_MEMORY_GIB));
        let effective_budget = if allocated_gib == 0 {
            usable_gib.max(u32::from(MIN_MEMORY_GIB))
        } else {
            usable_gib
        };
        let needed = allocated_gib.saturating_add(u32::from(requested_gib));
        if needed > effective_budget {
            return Err(Error::MemoryBudget {
                allocated_gib,
                requested_gib,
                budget_gib: effective_budget,
            });
        }
        Ok(())
    }

    /// Checks aggregate guest memory against this host's physical RAM.
    #[cfg(target_os = "linux")]
    pub fn host_check_memory_budget(allocated_gib: u32, requested_gib: u16) -> Result<()> {
        let (_, memory_bytes) = host_resources();
        Self::check_memory_budget(memory_bytes, allocated_gib, requested_gib)
    }

    pub fn check(&self, settings: &Settings) -> Result<()> {
        if !self.cpus.contains(&settings.cpus) {
            return Err(Error::Cpus {
                min: *self.cpus.start(),
                max: *self.cpus.end(),
            });
        }
        if !self.memory_gib.contains(&settings.memory_gib) {
            return Err(Error::Memory {
                min: *self.memory_gib.start(),
                max: *self.memory_gib.end(),
            });
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn host_resources() -> (usize, u64) {
    let host = objc2_foundation::NSProcessInfo::processInfo();
    (host.activeProcessorCount(), host.physicalMemory())
}

#[cfg(not(target_os = "macos"))]
fn host_resources() -> (usize, u64) {
    use sysinfo::{MemoryRefreshKind, RefreshKind, System};
    let cpus = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(usize::from(MIN_CPUS));
    let system = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram()),
    );
    (cpus, system.total_memory())
}

#[cfg(test)]
mod tests;
