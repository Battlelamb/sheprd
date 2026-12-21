//! Turns host window events into guest-agent requests: where a point in the
//! viewer lands on the guest's screen, which named key a keystroke is, and
//! how many wheel notches a scroll gesture adds up to.
//!
//! Pure and cross-platform so the AppKit window stays a thin shell.

use sheprd_machine_broker_client::agent::{
    MAX_MACHINE_SCROLL_DELTA, MachineButton, MachineModifier, Request as AgentRequest,
};
use std::time::{Duration, Instant};

/// Pointer travel, in view points, past which a press and release is a drag.
const DRAG_THRESHOLD_POINTS: f64 = 4.0;
/// Longest wait for a click's follow-up before sending it on its own.
pub const MAX_MULTI_CLICK_WAIT: Duration = Duration::from_millis(300);
/// Precise (trackpad) scroll points that add up to one wheel notch.
const PRECISE_POINTS_PER_NOTCH: f64 = 12.0;

// AppKit's `NSEventModifierFlags` bits.
const FLAG_SHIFT: usize = 1 << 17;
const FLAG_CONTROL: usize = 1 << 18;
const FLAG_OPTION: usize = 1 << 19;
const FLAG_COMMAND: usize = 1 << 20;

/// An axis-aligned rectangle in view points (AppKit's bottom-left origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The largest rectangle with the guest's aspect ratio centered in the view.
pub fn fit_rect(view_width: f64, view_height: f64, guest: (u32, u32)) -> Option<Rect> {
    let (guest_width, guest_height) = (f64::from(guest.0), f64::from(guest.1));
    if guest_width <= 0.0 || guest_height <= 0.0 || view_width <= 0.0 || view_height <= 0.0 {
        return None;
    }
    let scale = (view_width / guest_width).min(view_height / guest_height);
    let width = guest_width * scale;
    let height = guest_height * scale;
    Some(Rect {
        x: (view_width - width) / 2.0,
        y: (view_height - height) / 2.0,
        width,
        height,
    })
}

/// Maps a point in a non-flipped view to the guest's screen pixels, or `None`
/// when it falls in the letterbox around the picture.
pub fn to_guest(point: (f64, f64), view_size: (f64, f64), guest: (u32, u32)) -> Option<(u32, u32)> {
    let rect = fit_rect(view_size.0, view_size.1, guest)?;
    let fx = (point.0 - rect.x) / rect.width;
    // AppKit views grow upward; guest screens grow downward.
    let fy = 1.0 - (point.1 - rect.y) / rect.height;
    if !(0.0..=1.0).contains(&fx) || !(0.0..=1.0).contains(&fy) {
        return None;
    }
    let max_x = guest.0.saturating_sub(1);
    let max_y = guest.1.saturating_sub(1);
    let x = (fx * f64::from(guest.0))
        .floor()
        .clamp(0.0, f64::from(max_x)) as u32;
    let y = (fy * f64::from(guest.1))
        .floor()
        .clamp(0.0, f64::from(max_y)) as u32;
    Some((x, y))
}

/// Like [`to_guest`], but a point past the picture's edge lands on the
/// nearest edge pixel, so a drag released outside the view still ends there.
pub fn to_guest_clamped(
    point: (f64, f64),
    view_size: (f64, f64),
    guest: (u32, u32),
) -> Option<(u32, u32)> {
    let rect = fit_rect(view_size.0, view_size.1, guest)?;
    let x = point.0.clamp(rect.x, rect.x + rect.width);
    let y = point.1.clamp(rect.y, rect.y + rect.height);
    to_guest((x, y), view_size, guest)
}

/// The guest request for a pointer press at `down` released at `up` (both in
/// view points, already mapped to guest pixels alongside).
pub fn pointer_release(
    down_view: (f64, f64),
    up_view: (f64, f64),
    down_guest: (u32, u32),
    up_guest: (u32, u32),
    button: MachineButton,
    click_count: isize,
) -> AgentRequest {
    let travel = (up_view.0 - down_view.0).hypot(up_view.1 - down_view.1);
    if travel > DRAG_THRESHOLD_POINTS {
        AgentRequest::Drag {
            from_x: down_guest.0,
            from_y: down_guest.1,
            to_x: up_guest.0,
            to_y: up_guest.1,
            button,
        }
    } else {
        AgentRequest::Click {
            x: up_guest.0,
            y: up_guest.1,
            button,
            count: u8::try_from(click_count.clamp(1, 3)).unwrap_or(1),
        }
    }
}

/// Modifiers held in AppKit's `modifierFlags`, as the guest agent names them.
/// The function flag is left out: AppKit sets it on arrow and F-keys itself.
pub fn modifiers(flags: usize) -> Vec<MachineModifier> {
    let mut held = Vec::new();
    if flags & FLAG_COMMAND != 0 {
        held.push(MachineModifier::Cmd);
    }
    if flags & FLAG_CONTROL != 0 {
        held.push(MachineModifier::Control);
    }
    if flags & FLAG_OPTION != 0 {
        held.push(MachineModifier::Option);
    }
    if flags & FLAG_SHIFT != 0 {
        held.push(MachineModifier::Shift);
    }
    held
}

/// The guest request for a key press that skips text input: shortcuts (with
/// ⌘ or ⌃) and keys that print nothing go by key name with their modifiers.
/// Everything else goes through AppKit's text input, so dead keys and input
/// methods compose before [`typed_text`] sends the result.
pub fn direct_key(key_code: u16, flags: usize) -> Option<AgentRequest> {
    let name = key_name(key_code)?;
    let shortcut = flags & (FLAG_COMMAND | FLAG_CONTROL) != 0;
    (shortcut || !is_printing_key(name)).then(|| AgentRequest::Key {
        key: name.to_owned(),
        modifiers: modifiers(flags),
    })
}

/// The guest request for a key AppKit's text input could not turn into text
/// (`doCommandBySelector:`), by name, when it has one.
pub fn named_key(key_code: u16, flags: usize) -> Option<AgentRequest> {
    key_name(key_code).map(|name| AgentRequest::Key {
        key: name.to_owned(),
        modifiers: modifiers(flags),
    })
}

/// The guest request for text committed by AppKit's text input.
pub fn typed_text(text: &str) -> Option<AgentRequest> {
    (!text.is_empty() && !text.chars().any(char::is_control)).then(|| AgentRequest::Type {
        text: text.to_owned(),
    })
}

fn is_printing_key(name: &str) -> bool {
    name.chars().count() == 1 || name == "space"
}

/// The guest agent's name for a macOS virtual key code (ANSI positions).
pub fn key_name(key_code: u16) -> Option<&'static str> {
    KEY_NAMES
        .iter()
        .find(|(code, _)| *code == key_code)
        .map(|(_, name)| *name)
}

/// Mirrors `keyCodes` in `macos/sheprd-machine-agent/Input.swift`.
const KEY_NAMES: &[(u16, &str)] = &[
    (0, "a"),
    (1, "s"),
    (2, "d"),
    (3, "f"),
    (4, "h"),
    (5, "g"),
    (6, "z"),
    (7, "x"),
    (8, "c"),
    (9, "v"),
    (11, "b"),
    (12, "q"),
    (13, "w"),
    (14, "e"),
    (15, "r"),
    (16, "y"),
    (17, "t"),
    (18, "1"),
    (19, "2"),
    (20, "3"),
    (21, "4"),
    (22, "6"),
    (23, "5"),
    (24, "="),
    (25, "9"),
    (26, "7"),
    (27, "-"),
    (28, "8"),
    (29, "0"),
    (30, "]"),
    (31, "o"),
    (32, "u"),
    (33, "["),
    (34, "i"),
    (35, "p"),
    (36, "return"),
    (37, "l"),
    (38, "j"),
    (39, "'"),
    (40, "k"),
    (41, ";"),
    (42, "\\"),
    (43, ","),
    (44, "/"),
    (45, "n"),
    (46, "m"),
    (47, "."),
    (48, "tab"),
    (49, "space"),
    (50, "`"),
    (51, "delete"),
    (53, "escape"),
    (64, "f17"),
    // The keypad Enter key presses Return in the guest.
    (76, "return"),
    (79, "f18"),
    (80, "f19"),
    (90, "f20"),
    (96, "f5"),
    (97, "f6"),
    (98, "f7"),
    (99, "f3"),
    (100, "f8"),
    (101, "f9"),
    (103, "f11"),
    (105, "f13"),
    (106, "f16"),
    (107, "f14"),
    (109, "f10"),
    (111, "f12"),
    (113, "f15"),
    (115, "home"),
    (116, "pageup"),
    (117, "forwarddelete"),
    (118, "f4"),
    (119, "end"),
    (120, "f2"),
    (121, "pagedown"),
    (122, "f1"),
    (123, "left"),
    (124, "right"),
    (125, "down"),
    (126, "up"),
];

/// Sends each physical click to the guest exactly once.
///
/// The guest agent replays a whole sequence for `count`: a count of 2 posts
/// two clicks. So a click waits briefly for a follow-up, and a double-click
/// goes as one request with count 2 rather than as 1 and then 2.
#[derive(Debug, Default)]
pub struct ClickSequencer {
    pending: Option<PendingClick>,
    /// Clicks of the current sequence already sent.
    sent: u8,
}

#[derive(Debug)]
struct PendingClick {
    request: AgentRequest,
    count: u8,
    due: Instant,
}

impl ClickSequencer {
    /// A button went down. A first click starts a new sequence, sending any
    /// click still held back from the last one.
    pub fn press(&mut self, click_count: isize) -> Option<AgentRequest> {
        if click_count > 1 {
            return None;
        }
        self.sent = 0;
        self.pending.take().map(|pending| pending.request)
    }

    /// A button came up as a click at `(x, y)`, the sequence's `click_count`th.
    pub fn release(
        &mut self,
        x: u32,
        y: u32,
        button: MachineButton,
        click_count: isize,
        now: Instant,
        wait: Duration,
    ) -> Option<AgentRequest> {
        if self.sent > 0 {
            // The sequence's start already went out; this click is one more.
            self.sent = self.sent.saturating_add(1);
            return Some(AgentRequest::Click {
                x,
                y,
                button,
                count: 1,
            });
        }
        let count = u8::try_from(click_count.clamp(1, 3)).unwrap_or(1);
        self.pending = Some(PendingClick {
            request: AgentRequest::Click {
                x,
                y,
                button,
                count,
            },
            count,
            due: now + wait.min(MAX_MULTI_CLICK_WAIT),
        });
        None
    }

    /// The held-back click once no follow-up came in time.
    pub fn tick(&mut self, now: Instant) -> Option<AgentRequest> {
        if self
            .pending
            .as_ref()
            .is_none_or(|pending| now < pending.due)
        {
            return None;
        }
        let pending = self.pending.take()?;
        self.sent = pending.count;
        Some(pending.request)
    }

    /// Sends any held-back click now (before a drag, which ends the sequence).
    pub fn flush(&mut self) -> Option<AgentRequest> {
        self.sent = 0;
        self.pending.take().map(|pending| pending.request)
    }

    /// The held-back click to send ahead of `next`, so input stays in the
    /// order the person gave it: a key typed right after a click must land
    /// where the click put focus. Pointer moves and clicks do not end the
    /// wait for a follow-up click.
    pub fn before(&mut self, next: &AgentRequest) -> Option<AgentRequest> {
        match next {
            AgentRequest::Move { .. } | AgentRequest::Click { .. } => None,
            _ => self.flush(),
        }
    }
}

/// Adds scroll gesture deltas up into whole wheel notches, keeping the rest
/// for the next event so slow trackpad swipes still scroll.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollAccumulator {
    x: f64,
    y: f64,
}

impl ScrollAccumulator {
    /// Adds AppKit's `scrollingDelta{X,Y}` and returns the notches to send as
    /// `(delta_x, delta_y)` in the agent's sense (positive scrolls right/down),
    /// or `None` while they add up to less than one notch.
    pub fn push(&mut self, delta_x: f64, delta_y: f64, precise: bool) -> Option<(i32, i32)> {
        let per_notch = if precise {
            PRECISE_POINTS_PER_NOTCH
        } else {
            1.0
        };
        // AppKit reports content movement; the agent takes scroll direction.
        self.x -= delta_x / per_notch;
        self.y -= delta_y / per_notch;
        let (whole_x, whole_y) = (self.x.trunc(), self.y.trunc());
        if whole_x == 0.0 && whole_y == 0.0 {
            return None;
        }
        // Keep only the fraction: a flick past the agent's limit is dropped,
        // not replayed on later events.
        self.x -= whole_x;
        self.y -= whole_y;
        let limit = f64::from(MAX_MACHINE_SCROLL_DELTA);
        Some((
            whole_x.clamp(-limit, limit) as i32,
            whole_y.clamp(-limit, limit) as i32,
        ))
    }
}

#[cfg(test)]
mod tests;
