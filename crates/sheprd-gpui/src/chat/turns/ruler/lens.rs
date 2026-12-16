//! Match the turns mod's fourfold magnification over a three-tick radius.
use super::SPACING;
use crate::motion;
use std::{ops::Range, time::Instant};

#[derive(Default)]
pub(super) struct Lens {
    start: usize,
    wheel: f32,
    selected: Option<usize>,
    capacity: usize,
    open: motion::Toggle,
    // Relative to the visible page, so scrolling keeps the lens under the pointer.
    slot: usize,
    from: f32,
    since: Option<Instant>,
}

pub(super) struct Frame {
    focus: f32,
    pub strength: f32,
    pub moving: bool,
}

impl Frame {
    pub fn influence(&self, slot: usize) -> f32 {
        let distance = ((slot as f32 - self.focus).abs() / 3.).min(1.);
        self.strength * (1. + (distance * std::f32::consts::PI).cos()) / 2.
    }
}

impl Lens {
    pub fn page(&mut self, len: usize, height: f32, selected: Option<usize>) -> Range<usize> {
        let count = ((height / SPACING).floor() as usize).max(1).min(len);
        let max = len - count;
        self.start = self.start.min(max);
        // Keep manual scrolling until the reading position or viewport changes.
        if self.selected != selected || self.capacity != count {
            self.selected = selected;
            self.capacity = count;
            if let Some(index) = selected {
                self.start = index.saturating_sub(count / 2).min(max);
            }
        }
        self.start..self.start + count
    }

    pub fn scroll(&mut self, delta: f32, max: usize) {
        self.wheel -= delta;
        let steps = (self.wheel / SPACING).trunc() as isize;
        self.wheel %= SPACING;
        self.start = self.start.saturating_add_signed(steps).min(max);
    }

    pub fn frame(&self, now: Instant, reduced: bool) -> Frame {
        let target = self.slot as f32;
        if reduced {
            return Frame {
                focus: target,
                strength: if self.open.is_open() { 1. } else { 0. },
                moving: false,
            };
        }
        let progress = self
            .since
            .and_then(|since| motion::progress(since, now, motion::ENTER));
        Frame {
            focus: progress.map_or(target, |k| self.from + (target - self.from) * k),
            strength: self.open.shown(now),
            moving: self.open.moving(now) || progress.is_some(),
        }
    }

    pub fn point(&mut self, slot: usize, now: Instant) {
        let frame = self.frame(now, false);
        self.from = if frame.strength > 0. {
            frame.focus
        } else {
            slot as f32
        };
        self.slot = slot;
        self.since = Some(now);
        self.open.set(true, now, false);
    }

    pub fn leave(&mut self, now: Instant) {
        self.open.set(false, now, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_spreads_neighbors_and_reverses_without_jumping() {
        let mut lens = Lens::default();
        let now = motion::now();
        lens.point(4, now);
        let end = now + motion::ENTER;
        let frame = lens.frame(end, false);
        assert!(!frame.moving);
        assert_eq!(frame.influence(4), 1.);
        assert!(frame.influence(3) > frame.influence(2));
        assert_eq!(frame.influence(3), frame.influence(5));
        assert_eq!(frame.influence(7), 0.);
        lens.point(5, end);
        let mid = end + motion::ENTER / 2;
        let focus = lens.frame(mid, false).focus;
        assert!((4.0..5.0).contains(&focus));
        lens.point(3, mid);
        assert_eq!(lens.frame(mid, false).focus, focus);
        lens.leave(mid);
        assert_eq!(lens.frame(mid, true).strength, 0.);
        assert_eq!(lens.frame(mid + motion::LEAVE, false).strength, 0.);
    }

    #[test]
    fn wheel_scrolls_visible_ticks_until_the_reading_position_changes() {
        let mut lens = Lens::default();
        let height = SPACING * 4.;
        assert_eq!(lens.page(1000, height, Some(999)), 996..1000);
        lens.scroll(SPACING / 2., 996);
        lens.scroll(SPACING / 2., 996);
        assert_eq!(lens.page(1000, height, Some(999)), 995..999);
        assert_eq!(lens.page(1000, height, Some(10)), 8..12);
        assert_eq!(lens.page(1000, SPACING, Some(10)), 10..11);
        assert_eq!(lens.page(0, 0., None), 0..0);
    }
}
