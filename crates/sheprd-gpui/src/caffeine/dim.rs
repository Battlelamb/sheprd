//! Dims every display while the cup keeps them lit and nobody is there, so a
//! night of agents does not wear an OLED or burn a still window into a panel.
//!
//! It scales each display's gamma curve instead of setting its backlight:
//! external displays take that too, and macOS undoes it when the process
//! exits, so a crash cannot leave a dark screen behind. A `Dimmer` lives as
//! long as the hold it belongs to.

#![allow(unsafe_code)]

use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayGammaTableCapacity, CGDisplayRestoreColorSyncSettings, CGError,
    CGEventSource, CGEventSourceStateID, CGEventType, CGGetDisplayTransferByTable,
    CGGetOnlineDisplayList, CGSetDisplayTransferByTable,
};
use objc2_io_kit::IOPMCopyAssertionsByProcess;
use std::{
    ptr::NonNull,
    sync::{
        atomic::{AtomicU16, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::Duration,
};

/// How much of its curve a dimmed display keeps: about 1% of its light, still legible in a dark room.
const DIMMED: f32 = 0.12;
/// How often a dimmed display checks for input: a touch lights it at once.
const DIMMED_POLL: Duration = Duration::from_millis(100);
/// The longest a lit display goes without checking, so a changed setting or
/// a video that ended is noticed soon.
const LIT_POLL: Duration = Duration::from_secs(5);
const MAX_DISPLAYS: usize = 16;

/// Idle minutes before dimming, as the config last said; 0 never dims. Active
/// holds follow a change.
static AFTER_MINUTES: AtomicU16 = AtomicU16::new(0);

pub(super) fn set_after_minutes(minutes: u16) {
    AFTER_MINUTES.store(minutes, Ordering::Relaxed);
}

fn after() -> Option<Duration> {
    match AFTER_MINUTES.load(Ordering::Relaxed) {
        0 => None,
        minutes => Some(Duration::from_secs(u64::from(minutes) * 60)),
    }
}

/// Watches for idleness until dropped, which lights the displays again.
pub(super) struct Dimmer {
    /// Dropped to end the thread.
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Dimmer {
    pub(super) fn start() -> std::io::Result<Self> {
        let (stop, stopped) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("sheprd-dimmer".into())
            .spawn(move || {
                let mut dimmed = Dimmed::default();
                run(&stopped, after, idle, watched, |dim| dimmed.set(dim));
            })?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for Dimmer {
    fn drop(&mut self) {
        self.stop = None;
        if self
            .thread
            .take()
            .is_some_and(|thread| thread.join().is_err())
        {
            tracing::warn!(category = "caffeine", "the display dimmer panicked");
        }
    }
}

/// Calls `set` with whether to dim until `stop` closes, and always leaves the
/// displays lit. A dimmed state is set again on each check, which covers a
/// display plugged in or woken since.
fn run(
    stop: &Receiver<()>,
    after: impl Fn() -> Option<Duration>,
    idle: impl Fn() -> Duration,
    watched: impl Fn() -> bool,
    mut set: impl FnMut(bool),
) {
    let mut dimmed = false;
    loop {
        let (dim, wait) = next(dimmed, idle(), after(), &watched);
        if dim || dimmed {
            set(dim);
        }
        dimmed = dim;
        if stop.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
    if dimmed {
        set(false);
    }
}

/// Whether to be dimmed now, and how long until the next check.
fn next(
    dimmed: bool,
    idle: Duration,
    after: Option<Duration>,
    watched: impl Fn() -> bool,
) -> (bool, Duration) {
    match after {
        Some(after) if idle < after => (false, (after - idle).min(LIT_POLL)),
        // A video that starts on an already dimmed display does not light it.
        Some(_) if dimmed || !watched() => (true, DIMMED_POLL),
        _ => (false, LIT_POLL),
    }
}

/// How long since anyone touched a keyboard, mouse or trackpad. Events other
/// programs post do not count.
fn idle() -> Duration {
    // `kCGAnyInputEventType`, which the bindings leave out.
    const ANY_INPUT: CGEventType = CGEventType(u32::MAX);
    let seconds = CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::HIDSystemState,
        ANY_INPUT,
    );
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

/// The displays this process dimmed, with the curves to give back: a color
/// temperature or calibration tool may have set its own.
#[derive(Default)]
struct Dimmed(Vec<(CGDirectDisplayID, Curve)>);

impl Dimmed {
    fn set(&mut self, dim: bool) {
        let online = online_displays();
        if !dim {
            // One unplugged since starts from its own profile when it returns.
            let restored = self
                .0
                .drain(..)
                .filter(|(display, _)| online.contains(display))
                .fold(true, |all, (display, curve)| curve.apply(display) && all);
            if !restored {
                // Losing another tool's colors beats staying dark.
                CGDisplayRestoreColorSyncSettings();
            }
            return;
        }
        for display in online {
            if let Some((_, curve)) = self.0.iter().find(|(known, _)| *known == display) {
                curve.dimmed().apply(display);
                continue;
            }
            // One already dark was dimmed by another Sheprd, which lights it
            // again; keeping that curve would bring the dark back.
            if let Some(curve) = Curve::read(display).filter(|curve| !curve.is_dark())
                && curve.dimmed().apply(display)
            {
                self.0.push((display, curve));
            }
        }
    }
}

/// A display's gamma table: how much of each channel to show per input level.
#[derive(Clone, Debug, PartialEq)]
struct Curve {
    red: Vec<f32>,
    green: Vec<f32>,
    blue: Vec<f32>,
}

impl Curve {
    fn read(display: CGDirectDisplayID) -> Option<Self> {
        let capacity = CGDisplayGammaTableCapacity(display);
        let table = || vec![0.; capacity as usize];
        let (mut red, mut green, mut blue) = (table(), table(), table());
        let mut count = 0;
        // SAFETY: each table holds `capacity` samples and every pointer is
        // valid for the call.
        let read = unsafe {
            CGGetDisplayTransferByTable(
                display,
                capacity,
                red.as_mut_ptr(),
                green.as_mut_ptr(),
                blue.as_mut_ptr(),
                &raw mut count,
            )
        };
        if read != CGError::Success || count == 0 {
            return None;
        }
        for table in [&mut red, &mut green, &mut blue] {
            table.truncate(count as usize);
        }
        Some(Self { red, green, blue })
    }

    /// Whether the display took it; one just unplugged does not.
    fn apply(&self, display: CGDirectDisplayID) -> bool {
        let count = self.red.len().min(self.green.len()).min(self.blue.len());
        // SAFETY: each table holds at least `count` samples, and the call only
        // reads them.
        let applied = unsafe {
            CGSetDisplayTransferByTable(
                display,
                count as u32,
                self.red.as_ptr(),
                self.green.as_ptr(),
                self.blue.as_ptr(),
            )
        };
        applied == CGError::Success
    }

    fn dimmed(&self) -> Self {
        let scale = |table: &[f32]| table.iter().map(|level| level * DIMMED).collect();
        Self {
            red: scale(&self.red),
            green: scale(&self.green),
            blue: scale(&self.blue),
        }
    }

    /// Whether nothing shows brighter than a dimmed display would.
    fn is_dark(&self) -> bool {
        // Displays round what they store, hence the margin.
        [&self.red, &self.green, &self.blue]
            .into_iter()
            .flatten()
            .all(|level| *level <= DIMMED * 1.1)
    }
}

fn online_displays() -> Vec<CGDirectDisplayID> {
    let mut displays = vec![0; MAX_DISPLAYS];
    let mut count = 0;
    // SAFETY: `displays` holds `MAX_DISPLAYS` IDs and both pointers are valid
    // for the call.
    let listed = unsafe {
        CGGetOnlineDisplayList(MAX_DISPLAYS as u32, displays.as_mut_ptr(), &raw mut count)
    };
    displays.truncate(if listed == CGError::Success {
        count as usize
    } else {
        0
    });
    displays
}

/// Whether another app keeps the display on, as video players and calls do:
/// someone may be watching without touching anything.
fn watched() -> bool {
    let mut raw = std::ptr::null();
    // SAFETY: `raw` is valid for the call, which stores a dictionary this
    // function then owns, or leaves it null.
    let status = unsafe { IOPMCopyAssertionsByProcess(&raw mut raw) };
    let Some(raw) = NonNull::new(raw.cast_mut()).filter(|_| status == 0) else {
        return false;
    };
    // SAFETY: the call above gave us this reference, and documents process
    // IDs as keys and arrays of assertion dictionaries as values.
    let processes = unsafe {
        CFRetained::cast_unchecked::<CFDictionary<CFNumber, CFArray<CFDictionary<CFString, CFType>>>>(
            CFRetained::from_raw(raw),
        )
    };
    let (_, processes) = processes.to_vecs();
    processes
        .iter()
        .flat_map(|assertions| assertions.iter())
        .any(|assertion| {
            let text = |key: &'static str| {
                assertion
                    .get(&CFString::from_static_str(key))
                    .and_then(|value| value.downcast::<CFString>().ok())
                    .map(|value| value.to_string())
            };
            let on = assertion
                .get(&CFString::from_static_str("AssertLevel"))
                .and_then(|value| value.downcast::<CFNumber>().ok())
                .and_then(|level| level.as_i32())
                .is_some_and(|level| level != 0);
            on && text("AssertType").is_some_and(|kind| holds_display(&kind))
                // By name, not process: another Sheprd's cup is not a viewer.
                && text("AssertName").as_deref() != Some(super::DISPLAY_REASON)
        })
}

fn holds_display(kind: &str) -> bool {
    matches!(
        kind,
        "PreventUserIdleDisplaySleep" | "NoDisplaySleepAssertion"
    )
}

#[cfg(test)]
mod tests;
