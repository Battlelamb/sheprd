//! A provider's use in each of the last 24 clock hours, for the bars beside
//! the credit line. Hours are the viewer's local clock hours.
//!
//! Once the provider is fitted the day is in percent of the window. Each
//! rise between two close plan reads is spread over the hours it spans by
//! time, and a reply inside such a stretch is already counted by it; only
//! replies outside every stretch are priced with the fit's weights. So each
//! moment of use counts once, from reads where they exist and from replies
//! elsewhere. Until the provider is fitted, the day is this computer's
//! replies in API dollars.

use super::{HOUR_MS, ModelFit, PlanRead, Reply, price, rise};
use serde::{Deserialize, Serialize};

/// Clock hours in a day's bars, the current one last.
pub const HOURS: usize = 24;
/// Two reads further apart than this say nothing about the hours between.
const LONGEST_GAP_MS: i64 = HOUR_MS;

/// One clock hour's use.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct HourUse {
    /// Unix milliseconds when the hour began.
    pub start: i64,
    /// Percent of the window, or API dollars when the day is not in percent.
    pub used: f64,
}

/// The last [`HOURS`] clock hours, oldest first; the last is the hour now
/// running.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct DayUse {
    /// Whether `used` is percent of the window rather than API dollars.
    pub percent: bool,
    pub hours: Vec<HourUse>,
}

/// The viewer's offset from UTC at `now`, in milliseconds.
pub(super) fn local_offset(now: i64) -> i64 {
    use chrono::{Local, Offset, TimeZone};
    Local.timestamp_millis_opt(now).single().map_or(0, |at| {
        i64::from(at.offset().fix().local_minus_utc()) * 1000
    })
}

/// The day before `now` (with the viewer's UTC `offset` in milliseconds)
/// from the window's reads and this provider's replies (`mine`, indexes
/// into `replies`). `models` is the fit's weights, when it is fitted.
pub(super) fn day(
    window: &[&PlanRead],
    replies: &[Reply],
    mine: &[usize],
    models: Option<&[ModelFit]>,
    (now, offset): (i64, i64),
) -> DayUse {
    let current = now - (now + offset).rem_euclid(HOUR_MS);
    let first = current - (HOURS as i64 - 1) * HOUR_MS;
    let slot_of = |at: i64| (((at - first) / HOUR_MS) as usize).min(HOURS - 1);
    let mut used = [0.; HOURS];
    // Stretches between close reads, each with its rise.
    let stretches: Vec<(i64, i64, f64)> = match models {
        Some(_) => window
            .windows(2)
            .filter(|pair| pair[1].at - pair[0].at <= LONGEST_GAP_MS && pair[1].at > pair[0].at)
            .filter(|pair| pair[1].at > first && pair[0].at < now)
            .map(|pair| (pair[0].at, pair[1].at, rise(pair[0], pair[1])))
            .collect(),
        None => Vec::new(),
    };
    for &(from, to, amount) in &stretches {
        let length = (to - from) as f64;
        let (from, to) = (from.max(first), to.min(now));
        let mut at = from;
        while at < to {
            let slot = slot_of(at);
            let end = (first + (slot as i64 + 1) * HOUR_MS).min(to);
            used[slot] += amount * (end - at) as f64 / length;
            at = end;
        }
    }
    for &index in mine {
        let reply = &replies[index];
        if reply.at < first || reply.at > now {
            continue;
        }
        // Stretches follow one another, so the first ending at or after
        // the reply is the only one that can hold it.
        let next = stretches.partition_point(|&(_, to, _)| to < reply.at);
        let covered = stretches
            .get(next)
            .is_some_and(|&(from, _, _)| reply.at > from);
        if covered {
            continue;
        }
        let dollars = reply.dollars();
        used[slot_of(reply.at)] += match models {
            Some(models) => dollars * weight(models, &reply.model),
            None => dollars,
        };
    }
    DayUse {
        percent: models.is_some(),
        hours: (0..HOURS)
            .map(|slot| HourUse {
                start: first + slot as i64 * HOUR_MS,
                used: used[slot].max(0.),
            })
            .collect(),
    }
}

/// Percent of the window one API dollar of `model` uses.
fn weight(models: &[ModelFit], model: &str) -> f64 {
    let family = price::family(model);
    models
        .iter()
        .find(|fit| Some(fit.family.as_str()) == family)
        .map(|fit| fit.per_dollar)
        .unwrap_or_else(|| {
            let sum: f64 = models.iter().map(|fit| fit.per_dollar).sum();
            sum / models.len().max(1) as f64
        })
}

#[cfg(test)]
mod tests;
