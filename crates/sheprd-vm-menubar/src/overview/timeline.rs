//! Today's turns laid out as bars, one lane per machine or per project.

use super::{NO_PROJECT, Place, Who};
use crate::{activity::BUTTON_OWNER, clock::Clock};
use chrono::TimeZone;
use sheprd_machine_broker_client::protocol::{MachineInfo, Turn, TurnEnd};

const MINUTE_MS: u64 = 60 * 1000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
/// Turns of one agent this close together are one visit: agents often let go
/// and claim again between two steps.
const SAME_VISIT_MS: u64 = 2 * MINUTE_MS;
/// The least share of the lane a bar takes, so a short turn can be clicked.
const MIN_SHARE: f32 = 0.012;
const MAX_TICKS: u64 = 6;
/// Until this long after midnight, the evening before still shows.
const YOUNG_DAY_MS: u64 = 4 * HOUR_MS;

/// What a lane stands for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupBy {
    #[default]
    Machine,
    Project,
}

/// A stretch of time, in Unix milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: u64,
    pub end: u64,
}

impl Range {
    /// From the hour of today's first turn until now, and one hour at least:
    /// a morning without any use would only squeeze the rest. Just after
    /// midnight it is the last few hours instead.
    pub fn today<Tz: TimeZone>(turns: &[Turn], clock: &Clock<Tz>, now: u64) -> Self {
        let midnight = earliest(clock, now);
        let first = turns
            .iter()
            // The history also covers what ended yesterday.
            .filter(|turn| turn.ended_ms.is_none_or(|ended| ended > midnight))
            .map(|turn| turn.started_ms.max(midnight))
            .min()
            .unwrap_or(now);
        let start = clock
            .hour_start(first.min(now.saturating_sub(HOUR_MS)))
            .max(midnight);
        Self {
            start,
            end: now.max(start + 1),
        }
    }

    /// `Today`, unless it reaches back into yesterday.
    pub fn title<Tz: TimeZone>(&self, clock: &Clock<Tz>) -> &'static str {
        if self.start < clock.day_start(self.end) {
            "Last few hours"
        } else {
            "Today"
        }
    }

    /// Where `ms` falls in the range, from 0 to 1.
    pub fn share(&self, ms: u64) -> f32 {
        let length = self.end.saturating_sub(self.start).max(1);
        let into = ms.clamp(self.start, self.end) - self.start;
        (into as f64 / length as f64) as f32
    }

    /// The hours to label, and where.
    pub fn ticks<Tz: TimeZone>(&self, clock: &Clock<Tz>) -> Vec<(f32, String)> {
        let hours = (self.end - self.start) / HOUR_MS + 1;
        let step = hours.div_ceil(MAX_TICKS).max(1) * HOUR_MS;
        (self.start..self.end)
            .step_by(usize::try_from(step).unwrap_or(usize::MAX))
            .map(|ms| (self.share(ms), clock.time(ms)))
            // Leave room for "Now" at the end.
            .filter(|(share, _)| *share < 0.93)
            .collect()
    }
}

fn earliest<Tz: TimeZone>(clock: &Clock<Tz>, now: u64) -> u64 {
    let midnight = clock.day_start(now);
    if now.saturating_sub(midnight) < YOUNG_DAY_MS {
        clock.hour_start(now.saturating_sub(YOUNG_DAY_MS))
    } else {
        midnight
    }
}

/// One visit to a machine: a turn, or several close together.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    /// The first turn's id, which stays the same while the visit goes on.
    pub id: i64,
    pub machine: String,
    pub who: Who,
    pub left: f32,
    pub width: f32,
    /// Its line in the lane, when others in it overlap.
    pub row: usize,
    pub started_ms: u64,
    /// `None` while it is still going.
    pub ended_ms: Option<u64>,
    pub end: Option<TurnEnd>,
    pub commands: u32,
    pub screenshots: u32,
    pub inputs: u32,
}

impl Bar {
    /// `14 commands, 32 screenshots`, and how it ended.
    pub fn summary(&self) -> String {
        let counts: Vec<String> = [
            (self.commands, "command", "commands"),
            (self.screenshots, "screenshot", "screenshots"),
            (self.inputs, "click or key", "clicks and keys"),
        ]
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
        .collect();
        let did = if counts.is_empty() {
            "Looked around".to_owned()
        } else {
            counts.join(", ")
        };
        match self.end.and_then(end_label) {
            Some(end) if self.ended_ms.is_some() => format!("{did} · {end}"),
            _ => did,
        }
    }

    /// `17:05 to 18:09`, or `17:05 to now`.
    pub fn times<Tz: TimeZone>(&self, clock: &Clock<Tz>) -> String {
        let end = self
            .ended_ms
            .map_or_else(|| "now".to_owned(), |ms| clock.time(ms));
        format!("{} to {end}", clock.time(self.started_ms))
    }
}

fn end_label(end: TurnEnd) -> Option<&'static str> {
    match end {
        TurnEnd::Disconnected => Some("You disconnected all agents"),
        TurnEnd::Expired => Some("Went quiet"),
        TurnEnd::HandedBack => Some("Handed back"),
        TurnEnd::HandedOff => Some("Handed to someone else"),
        TurnEnd::Interrupted => Some("Sheprd VM stopped"),
        TurnEnd::Parked | TurnEnd::TakenOver => Some("You took over"),
        TurnEnd::Released | TurnEnd::Unknown => None,
    }
}

/// One line of the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub title: String,
    /// The worktree of a project lane.
    pub subtitle: Option<String>,
    /// The machine to open when its title is clicked, if it still exists.
    pub machine: Option<String>,
    pub bars: Vec<Bar>,
    /// Lines needed so that no two bars overlap.
    pub rows: usize,
}

/// Lays out `turns` over `range`. `machines` gives every machine a lane, even
/// one nobody used; machines deleted since keep theirs, after the others.
pub fn lanes(turns: &[Turn], machines: &[MachineInfo], range: Range, by: GroupBy) -> Vec<Lane> {
    let visits = visits(turns, range);
    match by {
        GroupBy::Machine => {
            let gone = {
                let mut gone: Vec<&str> = visits
                    .iter()
                    .map(|bar| bar.machine.as_str())
                    .filter(|name| machines.iter().all(|machine| machine.name != *name))
                    .collect();
                gone.sort_unstable();
                gone.dedup();
                gone
            };
            machines
                .iter()
                .map(|machine| (machine.name.as_str(), true))
                .chain(gone.into_iter().map(|name| (name, false)))
                .map(|(name, exists)| {
                    let bars = visits.iter().filter(|bar| bar.machine == name);
                    let subtitle = (!exists).then(|| "Deleted".to_owned());
                    lane(
                        name.to_owned(),
                        subtitle,
                        exists.then(|| name.to_owned()),
                        bars.cloned().collect(),
                    )
                })
                .collect()
        }
        GroupBy::Project => {
            let mut keys: Vec<ProjectKey> = visits.iter().map(ProjectKey::of).collect();
            keys.sort();
            keys.dedup();
            keys.into_iter()
                .map(|key| {
                    let bars = visits.iter().filter(|bar| ProjectKey::of(bar) == key);
                    let bars = bars.cloned().collect();
                    match key {
                        ProjectKey::Place(place) => lane(place.project, place.worktree, None, bars),
                        ProjectKey::NotShared => lane(NO_PROJECT.to_owned(), None, None, bars),
                        ProjectKey::You => lane("You".to_owned(), None, None, bars),
                    }
                })
                .collect()
        }
    }
}

/// Projects by name, then agents that name none, then the person.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ProjectKey {
    Place(Place),
    NotShared,
    You,
}

impl ProjectKey {
    fn of(bar: &Bar) -> Self {
        match &bar.who.place {
            _ if bar.who.kind == super::Driving::You => Self::You,
            Some(place) => Self::Place(place.clone()),
            None => Self::NotShared,
        }
    }
}

fn lane(
    title: String,
    subtitle: Option<String>,
    machine: Option<String>,
    mut bars: Vec<Bar>,
) -> Lane {
    // The first line free by the time a bar starts takes it.
    let mut free_from: Vec<f32> = Vec::new();
    for bar in &mut bars {
        let end = bar.left + bar.width;
        // Bars that only touch share a line.
        let open = free_from.iter().position(|free| bar.left + 0.0005 >= *free);
        bar.row = open.unwrap_or(free_from.len());
        match open {
            Some(row) => free_from[row] = end,
            None => free_from.push(end),
        }
    }
    Lane {
        title,
        subtitle,
        machine,
        rows: free_from.len().max(1),
        bars,
    }
}

/// The turns in `range`, oldest first, with close ones by one owner joined.
fn visits(turns: &[Turn], range: Range) -> Vec<Bar> {
    let mut shown: Vec<&Turn> = turns
        .iter()
        .filter(|turn| {
            // What a button of the app needed for a moment is no visit.
            turn.owner.id != BUTTON_OWNER
                && turn.started_ms < range.end
                && turn.ended_ms.is_none_or(|end| end > range.start)
        })
        .collect();
    shown.sort_by_key(|turn| (turn.started_ms, turn.id));

    let mut bars: Vec<Bar> = Vec::new();
    for turn in shown {
        let who = Who::new(&turn.owner, false);
        let last = bars
            .iter_mut()
            .rev()
            .find(|bar| bar.machine == turn.machine);
        if let Some(last) = last
            && last.who == who
            && last
                .ended_ms
                .is_some_and(|end| turn.started_ms.saturating_sub(end) <= SAME_VISIT_MS)
        {
            last.ended_ms = turn.ended_ms;
            last.end = turn.end;
            last.commands = last.commands.saturating_add(turn.commands);
            last.screenshots = last.screenshots.saturating_add(turn.screenshots);
            last.inputs = last.inputs.saturating_add(turn.inputs);
            continue;
        }
        bars.push(Bar {
            id: turn.id,
            machine: turn.machine.clone(),
            who,
            left: 0.0,
            width: 0.0,
            row: 0,
            started_ms: turn.started_ms,
            ended_ms: turn.ended_ms,
            end: turn.end,
            commands: turn.commands,
            screenshots: turn.screenshots,
            inputs: turn.inputs,
        });
    }
    for bar in &mut bars {
        let left = range.share(bar.started_ms);
        let right = range.share(bar.ended_ms.unwrap_or(range.end));
        bar.width = (right - left).max(MIN_SHARE);
        bar.left = left.min(1.0 - bar.width);
    }
    bars
}

#[cfg(test)]
mod tests;
