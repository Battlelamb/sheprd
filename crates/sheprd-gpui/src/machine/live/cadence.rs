//! Adaptive frame pacing and resolution controller for live VM viewers.

use std::time::Duration;

/// Live cadence bounds (ms): fast when active, exponential backoff when idle.
pub(super) const LIVE_FAST_MS: u64 = 450;
pub(super) const LIVE_MAX_IDLE_MS: u64 = 3_000;
/// Slow ("Eco") cadence bounds (ms): minimal CPU and bandwidth.
pub(super) const SLOW_FAST_MS: u64 = 2_500;
pub(super) const SLOW_MAX_IDLE_MS: u64 = 5_000;
/// RTT threshold above which requested frame width shrinks to keep latency low.
const SLOW_RTT: Duration = Duration::from_millis(900);
/// RTT threshold below which requested frame width can grow back.
const QUICK_RTT: Duration = Duration::from_millis(450);

const LIVE_MIN_WIDTH: u32 = 640;
const LIVE_COMPACT_MAX_WIDTH: u32 = 1280;
const LIVE_TALL_MAX_WIDTH: u32 = 1920;
const LIVE_COMPACT_QUALITY: u8 = 80;
const LIVE_TALL_QUALITY: u8 = 85;
const SLOW_MIN_WIDTH: u32 = 512;
const SLOW_MAX_WIDTH: u32 = 960;
const SLOW_QUALITY: u8 = 70;
const WIDTH_GROW_STEP: u32 = 128;

/// Streaming cadence chosen by the viewer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum StreamMode {
    /// Fast adaptive updates (~2 fps polling or 20 fps push when active).
    #[default]
    Live,
    /// Low-bandwidth periodic updates (2.5s active, 5s idle, up to 960px q=70).
    Slow,
    /// No frames fetched.
    Paused,
}

impl StreamMode {
    pub(crate) fn toggle_speed(self) -> Self {
        match self {
            Self::Live => Self::Slow,
            Self::Slow | Self::Paused => Self::Live,
        }
    }

    pub(crate) fn toggle_pause(self, resume_to: Self) -> Self {
        match self {
            Self::Paused => match resume_to {
                Self::Paused => Self::Live,
                other => other,
            },
            Self::Live | Self::Slow => Self::Paused,
        }
    }
}

/// Adaptive pacing and resolution controller for one live VM viewer.
#[derive(Clone, Debug)]
pub(crate) struct Cadence {
    pub(crate) mode: StreamMode,
    /// Last non-paused mode to restore when resuming.
    pub(crate) resume_mode: StreamMode,
    pub(crate) unchanged_streak: u32,
    pub(crate) width: u32,
    pub(crate) last_activity_seq: u64,
}

impl Default for Cadence {
    fn default() -> Self {
        Self {
            mode: StreamMode::Live,
            resume_mode: StreamMode::Live,
            unchanged_streak: 0,
            width: LIVE_TALL_MAX_WIDTH,
            last_activity_seq: 0,
        }
    }
}

impl Cadence {
    pub(crate) fn set_mode(&mut self, mode: StreamMode) {
        if mode != StreamMode::Paused {
            self.resume_mode = mode;
        }
        self.mode = mode;
        self.unchanged_streak = 0;
    }

    fn bounds(&self, tall: bool) -> (u32, u32, u8) {
        match self.mode {
            StreamMode::Slow => (SLOW_MIN_WIDTH, SLOW_MAX_WIDTH, SLOW_QUALITY),
            StreamMode::Live | StreamMode::Paused => {
                if tall {
                    (LIVE_MIN_WIDTH, LIVE_TALL_MAX_WIDTH, LIVE_TALL_QUALITY)
                } else {
                    (LIVE_MIN_WIDTH, LIVE_COMPACT_MAX_WIDTH, LIVE_COMPACT_QUALITY)
                }
            }
        }
    }

    /// Target `(width, quality)` for the next frame request, adapted to mode,
    /// expanded height (`tall`), and recent capture RTT.
    pub(crate) fn params(&self, tall: bool) -> (u32, u8) {
        let (min_width, max_width, quality) = self.bounds(tall);
        (self.width.clamp(min_width, max_width), quality)
    }

    /// Records a completed frame fetch and returns the delay before the next one.
    pub(crate) fn on_frame(
        &mut self,
        changed: bool,
        took: Duration,
        activity_seq: u64,
        tall: bool,
    ) -> Duration {
        let activity_bumped = activity_seq != self.last_activity_seq;
        self.last_activity_seq = activity_seq;
        let (min_width, max_width, _) = self.bounds(tall);
        if took > SLOW_RTT {
            let requested = self.width.clamp(min_width, max_width);
            self.width = (requested * 3 / 4).clamp(min_width, max_width);
        } else if took < QUICK_RTT {
            self.width = self
                .width
                .saturating_add(WIDTH_GROW_STEP)
                .clamp(min_width, LIVE_TALL_MAX_WIDTH);
        }
        if changed || activity_bumped {
            self.unchanged_streak = 0;
        } else {
            self.unchanged_streak = self.unchanged_streak.saturating_add(1);
        }
        self.next_delay()
    }

    /// Delay before the next capture based on current mode and idle streak.
    pub(crate) fn next_delay(&self) -> Duration {
        let (base, max) = match self.mode {
            StreamMode::Live => (LIVE_FAST_MS, LIVE_MAX_IDLE_MS),
            StreamMode::Slow => (SLOW_FAST_MS, SLOW_MAX_IDLE_MS),
            StreamMode::Paused => return Duration::from_secs(60),
        };
        let shift = self.unchanged_streak.min(4);
        let ms = base.saturating_mul(1u64 << shift).min(max);
        Duration::from_millis(ms)
    }
}
