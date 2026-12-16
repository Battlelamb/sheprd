//! A provider's use in each of the last 24 clock hours, for the bars beside
//! the credit line. Hours that plan reads cover take the window's own rise;
//! the others price this computer's replies in the window's percent once the
//! provider is fitted, or stay in API dollars until it is.

use super::{HOUR_MS, ModelFit, PlanRead, Reply, price, window_use};
use serde::{Deserialize, Serialize};

/// Clock hours in a day's bars, the current one last.
pub const HOURS: usize = 24;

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

/// The day before `now` from the window's reads and this provider's replies
/// (`mine`, indexes into `replies`). `models` is the fit's weights, when the
/// provider is fitted.
pub(super) fn day(
    window: &[&PlanRead],
    replies: &[Reply],
    mine: &[usize],
    models: Option<&[ModelFit]>,
    now: i64,
) -> DayUse {
    let current = now - now.rem_euclid(HOUR_MS);
    let first = current - (HOURS as i64 - 1) * HOUR_MS;
    let mut priced = [0.; HOURS];
    for &index in mine {
        let reply = &replies[index];
        if reply.at < first || reply.at > now {
            continue;
        }
        let slot = ((reply.at - first) / HOUR_MS) as usize;
        let dollars = reply.dollars();
        priced[slot.min(HOURS - 1)] += match models {
            Some(models) => dollars * weight(models, &reply.model),
            None => dollars,
        };
    }
    let hours = (0..HOURS)
        .map(|slot| {
            let start = first + slot as i64 * HOUR_MS;
            let read = models.and_then(|_| window_use(window, start, (start + HOUR_MS).min(now)));
            HourUse {
                start,
                used: read.unwrap_or(priced[slot]).max(0.),
            }
        })
        .collect();
    DayUse {
        percent: models.is_some(),
        hours,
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
