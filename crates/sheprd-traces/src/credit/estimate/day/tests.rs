#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::usage::{Speed, Tokens};

const MINUTE: i64 = 60 * 1000;
const OPUS: &str = "claude-opus-5-5";

fn reply(at: i64) -> Reply {
    Reply {
        at,
        session: "chat".into(),
        model: OPUS.into(),
        speed: Speed::Standard,
        tokens: Tokens {
            input: 1_000,
            output: 2_000,
            ..Tokens::default()
        },
    }
}

fn read(at: i64, used: f64) -> PlanRead {
    PlanRead {
        at,
        host: "local".into(),
        provider: "claude".into(),
        account: None,
        window: "session".into(),
        used,
        resets_at: Some(600 * HOUR_MS),
        length_s: Some(5 * 3600),
    }
}

fn opus(per_dollar: f64) -> ModelFit {
    ModelFit {
        family: OPUS.into(),
        per_dollar,
        measured: true,
        dollars: 10.,
        spans: 10,
    }
}

#[test]
fn replies_fall_in_their_clock_hour_and_the_current_hour_is_last() {
    let now = 500 * HOUR_MS + 20 * MINUTE;
    let replies = [
        reply(now - 30 * HOUR_MS),
        reply(now - 23 * HOUR_MS - 10 * MINUTE),
        reply(now - 2 * HOUR_MS),
        reply(now - 10 * MINUTE),
        reply(now - 5 * MINUTE),
        reply(now + MINUTE),
    ];
    let mine: Vec<usize> = (0..replies.len()).collect();
    let one = replies[0].dollars();
    let day = day(&[], &replies, &mine, None, now);
    assert!(!day.percent);
    assert_eq!(day.hours.len(), HOURS);
    assert_eq!(day.hours[HOURS - 1].start, 500 * HOUR_MS);
    assert_eq!(day.hours[0].start, 477 * HOUR_MS);
    let used: Vec<f64> = day.hours.iter().map(|hour| hour.used).collect();
    assert_eq!(used[HOURS - 1], 2. * one, "the running hour");
    assert_eq!(used[HOURS - 3], one);
    assert_eq!(used[0], one, "the first clock hour of the day");
    assert_eq!(
        used.iter().sum::<f64>(),
        4. * one,
        "older and future replies are left out"
    );
}

#[test]
fn a_fitted_day_takes_covered_hours_from_reads_and_prices_the_rest() {
    let now = 500 * HOUR_MS + 30 * MINUTE;
    let current = 500 * HOUR_MS;
    // Reads cover the hour before the current one, and the current one.
    let reads = [
        read(current - HOUR_MS - 10 * MINUTE, 10.),
        read(current - 5 * MINUTE, 14.),
        read(now - 5 * MINUTE, 15.),
    ];
    let window: Vec<&PlanRead> = reads.iter().collect();
    let replies = [reply(current - 5 * HOUR_MS), reply(current - 30 * MINUTE)];
    let one = replies[0].dollars();
    let day = day(&window, &replies, &[0, 1], Some(&[opus(2.)]), now);
    assert!(day.percent);
    let used: Vec<f64> = day.hours.iter().map(|hour| hour.used).collect();
    assert_eq!(used[HOURS - 1], 1., "the running hour from reads");
    assert_eq!(used[HOURS - 2], 4., "a covered hour ignores its replies");
    assert_eq!(used[HOURS - 6], 2. * one, "an uncovered hour is priced");
}
