//! What the app and the service say to each other.
//!
//! The service outlives the app, so after an update a newer app talks to the
//! service of an older one for as long as that one's machines run. Add fields
//! with a default, and raise [`PROTOCOL`] only for a change an older service
//! would get wrong: the app then has the service save its machines and make
//! way for its own.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const PROTOCOL: u32 = 1;

/// The most pixels on a side of a machine's screen.
pub const MAX_SIDE: u16 = 8192;
/// The fewest a screen that follows its tab shrinks to.
pub const MIN_SIDE: u16 = 320;

/// What a machine boots from, its small files read and its large ones named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "guest", rename_all = "snake_case")]
pub enum Boot {
    Macos {
        hardware: Vec<u8>,
        identity: Vec<u8>,
        auxiliary: PathBuf,
        /// The installer disk of Sheprd Agent, attached read-only.
        installer: Option<PathBuf>,
    },
    LinuxEfi {
        identity: Vec<u8>,
        efi_vars: PathBuf,
        seed_iso: Option<PathBuf>,
        serial_log: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Guest {
    Macos,
    Linux,
}

/// A machine to start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spec {
    pub name: String,
    pub cpus: u16,
    pub memory_gib: u16,
    pub width: u16,
    pub height: u16,
    /// Whether its screen follows the size of the tab that shows it.
    pub fit: bool,
    pub disk: PathBuf,
    pub mac_address: String,
    pub boot: Boot,
    /// Where its state is saved, for a guest that can be saved.
    pub state_file: Option<PathBuf>,
    /// Whether to resume from `state_file` rather than boot.
    pub resume: bool,
}

impl Spec {
    pub fn guest(&self) -> Guest {
        match self.boot {
            Boot::Macos { .. } => Guest::Macos,
            Boot::LinuxEfi { .. } => Guest::Linux,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    Starting,
    Running,
    /// Its state is being written, or it is being stopped.
    Saving,
    Stopped,
    Failed {
        message: String,
    },
}

impl State {
    /// Whether the machine still exists in the service.
    pub fn is_live(&self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Saving)
    }
}

/// A machine the service has, as any app that connects can show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub name: String,
    pub guest: Guest,
    pub fit: bool,
    /// Grows with every change to any machine, while the service runs. An
    /// answer may be read after the events that followed it, so an app
    /// ignores what is older than what it knows.
    pub revision: u64,
    #[serde(flatten)]
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    /// Answered with [`Reply::Hello`]. Events follow from then on.
    Hello,
    /// Answered once the machine runs, or could not.
    Start {
        spec: Spec,
    },
    /// Saves a machine's state and stops it. One that cannot be saved goes on
    /// running.
    Suspend {
        name: String,
    },
    /// Stops a machine at once, as a power cut would.
    Stop {
        name: String,
    },
    /// Presses the machine's power button. The guest may ask its user first.
    ShutDown {
        name: String,
    },
    /// Opens a socket to `port` in the guest, which comes with the answer.
    Connect {
        name: String,
        port: u32,
    },
    /// Sends the machine's frames and cursor until [`Self::Unwatch`].
    Watch {
        name: String,
    },
    Unwatch {
        name: String,
    },
    /// Gives a machine whose screen follows its tab a new size, in pixels.
    Resize {
        name: String,
        width: u16,
        height: u16,
        /// Whether the host's screen is a Retina one.
        retina: bool,
    },
    Input {
        name: String,
        input: Input,
    },
    /// Asks Apple for the newest macOS this Mac can run. Answered with
    /// [`Reply::Macos`]. This and the requests below are understood by a
    /// service whose [`Reply::Hello`] says it `installs`.
    LatestMacos,
    /// Installs the restore image at `image` onto the new machine `spec`
    /// describes. Answered once it is under way; it is stopped if the app
    /// that asked goes away.
    Install {
        spec: Spec,
        image: PathBuf,
    },
    /// How machine `name`'s install goes. Answered with
    /// [`Reply::Installing`] while it runs, and once with how it ended.
    InstallProgress {
        name: String,
    },
    /// Stops machine `name`'s install, which then ends as failed.
    CancelInstall {
        name: String,
    },
}

/// The newest macOS Apple offers this Mac, and what a machine needs to run it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub url: String,
    pub build: String,
    /// As people read it: 26.1, or 15.6.1.
    pub version: String,
    /// The hardware model a machine for it is made with.
    pub hardware: Vec<u8>,
    pub min_cpus: u16,
    pub min_memory_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Hello {
        protocol: u32,
        machines: Vec<Machine>,
        /// Whether it can put macOS on a new machine. An older one cannot.
        #[serde(default)]
        installs: bool,
    },
    Macos {
        release: Release,
    },
    Installing {
        percent: u8,
    },
    Done,
    Refused {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Changed {
        machine: Machine,
    },
    /// A frame, whose surface comes with it. The next follows the answer, so
    /// an app that falls behind skips frames rather than queueing them.
    Frame {
        name: String,
    },
    /// The guest's cursor, whose picture comes with it. Without one the host
    /// shows its own arrow. Sizes are fractions of the screen's width.
    Cursor {
        name: String,
        width: f64,
        height: f64,
        hot_x: f64,
        hot_y: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pointer {
    Moved,
    Down(Button),
    Up(Button),
    Dragged(Button),
}

/// Something the user did in a machine's tab. Modifiers are AppKit's flags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "input", rename_all = "snake_case")]
pub enum Input {
    Key {
        down: bool,
        code: u16,
        modifiers: usize,
        characters: String,
        plain: String,
        repeat: bool,
    },
    Modifiers {
        code: u16,
        modifiers: usize,
    },
    /// `x` and `y` are fractions of the screen, from its bottom left.
    Pointer {
        pointer: Pointer,
        x: f64,
        y: f64,
        modifiers: usize,
        clicks: isize,
    },
    /// A scroll or a trackpad gesture, as Core Graphics writes it, which
    /// keeps its phases and momentum. `x` and `y` are as a pointer's: the
    /// event itself was on the app's window, not the guest's screen.
    Gesture {
        gesture: Gesture,
        x: f64,
        y: f64,
        event: Vec<u8>,
    },
    /// Whether the machine's tab has the keyboard. Losing it lets go of every
    /// key the guest holds.
    Focus {
        focused: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    Scroll,
    Magnify,
    Rotate,
    SmartMagnify,
}

/// `width` by `height` as a screen can have it: within bounds, and even, as
/// guests expect.
pub fn screen_size(width: f64, height: f64) -> (u16, u16) {
    let side = |length: f64| {
        let length = if length.is_finite() { length } else { 0. };
        // The clamp keeps it within `u16`.
        (length.clamp(f64::from(MIN_SIDE), f64::from(MAX_SIDE)) as u16) & !1
    };
    (side(width), side(height))
}

#[cfg(test)]
mod tests;
