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

fn used(day: &DayUse) -> Vec<f64> {
    day.hours.iter().map(|hour| hour.used).collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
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
    let day = day(&[], &replies, &mine, None, (now, 0));
    assert!(!day.percent);
    assert_eq!(day.hours.len(), HOURS);
    assert_eq!(day.hours[HOURS - 1].start, 500 * HOUR_MS);
    assert_eq!(day.hours[0].start, 477 * HOUR_MS);
    let used = used(&day);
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
fn hours_follow_the_viewers_clock_in_a_half_hour_zone() {
    // 14:10 in India (UTC+5:30) is 08:40 UTC.
    let offset = (5 * 60 + 30) * MINUTE;
    let now = 500 * HOUR_MS + 40 * MINUTE;
    let replies = [reply(now - 15 * MINUTE), reply(now - 5 * MINUTE)];
    let day = day(&[], &replies, &[0, 1], None, (now, offset));
    let current = day.hours[HOURS - 1].start;
    assert_eq!(current, now - 10 * MINUTE, "the hour began at local 14:00");
    assert_eq!((current + offset).rem_euclid(HOUR_MS), 0);
    let used = used(&day);
    assert_eq!(used[HOURS - 1], replies[1].dollars(), "since 14:00 only");
    assert_eq!(used[HOURS - 2], replies[0].dollars());
}

#[test]
fn a_fitted_day_spreads_rises_over_their_hours_and_prices_the_rest() {
    let now = 500 * HOUR_MS + 30 * MINUTE;
    let current = 500 * HOUR_MS;
    let reads = [
        read(current - 50 * MINUTE, 10.),
        read(current - 5 * MINUTE, 14.),
        read(now - 5 * MINUTE, 15.),
    ];
    let window: Vec<&PlanRead> = reads.iter().collect();
    let replies = [reply(current - 5 * HOUR_MS), reply(current - 30 * MINUTE)];
    let one = replies[0].dollars();
    let day = day(&window, &replies, &[0, 1], Some(&[opus(2.)]), (now, 0));
    assert!(day.percent);
    let used = used(&day);
    // 4% within the hour before; then 1% over 30 minutes, 5 before the
    // hour and 25 in the running one.
    assert!(close(used[HOURS - 2], 4. + 1. / 6.), "{used:?}");
    assert!(
        close(used[HOURS - 1], 5. / 6.),
        "the running hour: {used:?}"
    );
    assert_eq!(used[HOURS - 6], 2. * one, "an uncovered hour is priced");
    assert!(
        close(used.iter().sum(), 5. + 2. * one),
        "the read reply is not priced again: {used:?}"
    );
}

#[test]
fn use_between_reads_counts_once_across_a_covered_and_an_uncovered_hour() {
    // Reads at 13:30 (0%) and 14:10 (10%), and a reply at 13:45 that the
    // fit would price at 10%: the day holds 10%, not 20%.
    let now = 500 * HOUR_MS + 20 * MINUTE;
    let at = |minutes: i64| 499 * HOUR_MS + minutes * MINUTE;
    let reads = [read(at(30), 0.), read(at(70), 10.)];
    let window: Vec<&PlanRead> = reads.iter().collect();
    let replies = [reply(at(45))];
    let per_dollar = 10. / replies[0].dollars();
    let day = day(&window, &replies, &[0], Some(&[opus(per_dollar)]), (now, 0));
    let used = used(&day);
    assert!(close(used.iter().sum(), 10.), "{used:?}");
    assert!(close(used[HOURS - 2], 7.5), "{used:?}");
    assert!(close(used[HOURS - 1], 2.5), "{used:?}");
}

#[test]
fn plan_read_only_provider_spreads_rises_without_replies() {
    let now = 500 * HOUR_MS + 30 * MINUTE;
    let current = 500 * HOUR_MS;
    let reads = [
        read(current - 20 * MINUTE, 10.),
        read(now - 10 * MINUTE, 14.),
    ];
    let window: Vec<&PlanRead> = reads.iter().collect();
    let day = day(&window, &[], &[], None, (now, 0));
    assert!(day.percent);
    assert!(!day.tokens);
    let used = used(&day);
    assert!(close(used.iter().sum(), 4.), "{used:?}");
    assert!(close(used[HOURS - 2], 2.), "{used:?}");
    assert!(close(used[HOURS - 1], 2.), "{used:?}");
}

#[test]
fn unpriced_replies_fall_back_to_token_bars() {
    let now = 500 * HOUR_MS + 20 * MINUTE;
    let replies = [Reply {
        at: now - 5 * MINUTE,
        session: "s1".into(),
        model: "gpt-9.9-unpriced".into(),
        speed: Speed::Standard,
        tokens: Tokens {
            input: 500_000,
            output: 100_000,
            ..Tokens::default()
        },
    }];
    let day = day(&[], &replies, &[0], None, (now, 0));
    assert!(!day.percent);
    assert!(day.tokens);
    assert_eq!(day.hours[HOURS - 1].used, 600_000.);
}
