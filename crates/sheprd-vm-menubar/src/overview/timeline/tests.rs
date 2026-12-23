#![allow(clippy::unwrap_used)]

use super::*;
use chrono::Utc;
use sheprd_machine_broker_client::protocol::{
    GuestOs, MachineState, Owner, OwnerContext, OwnerKind,
};

const CLOCK: Clock<Utc> = Clock {
    zone: Utc,
    twelve_hour: false,
};
/// 2026-12-21 00:00 UTC.
const DAY: u64 = 1_797_811_200_000;

fn at(hour: u64, minute: u64) -> u64 {
    DAY + hour * HOUR_MS + minute * MINUTE_MS
}

fn owner(label: &str, place: Option<(&str, &str)>) -> Owner {
    let kind = if label == "You" {
        OwnerKind::Human
    } else {
        OwnerKind::Agent
    };
    let mut owner = Owner::new(label, label, kind).unwrap();
    owner.context = place.map(|(project, worktree)| {
        Box::new(OwnerContext::new(project, Some(worktree.to_owned())).unwrap())
    });
    owner
}

fn turn(id: i64, machine: &str, owner: Owner, from: u64, to: Option<u64>) -> Turn {
    Turn {
        id,
        machine: machine.into(),
        owner,
        started_ms: from,
        ended_ms: to,
        end: to.map(|_| TurnEnd::Released),
        commands: 1,
        screenshots: 0,
        inputs: 0,
    }
}

fn machine(name: &str) -> MachineInfo {
    MachineInfo {
        name: name.into(),
        guest_os: GuestOs::Macos,
        state: MachineState::Stopped,
        saved: false,
        ready: false,
        disk_bytes: 0,
        driver: None,
        watchers: 0,
        disposable: false,
        source_image: None,
        parked: None,
    }
}

#[test]
fn the_range_starts_at_the_hour_of_todays_first_turn() {
    let now = at(20, 42);
    let turns = [
        turn(1, "dev", owner("Codex", None), at(17, 20), Some(at(18, 0))),
        turn(2, "dev", owner("Codex", None), at(19, 0), None),
    ];
    let range = Range::today(&turns, &CLOCK, now);
    assert_eq!((range.start, range.end), (at(17, 0), now));
    let hours: Vec<String> = range.ticks(&CLOCK).into_iter().map(|tick| tick.1).collect();
    assert_eq!(hours, ["17:00", "18:00", "19:00", "20:00"]);
}

#[test]
fn a_turn_from_yesterday_starts_the_range_at_midnight() {
    let turns = [turn(1, "dev", owner("Codex", None), DAY - HOUR_MS, None)];
    let range = Range::today(&turns, &CLOCK, at(9, 30));
    assert_eq!(range.start, DAY);
    let lanes = lanes(&turns, &[machine("dev")], range, GroupBy::Machine);
    assert_eq!((lanes[0].bars[0].left, lanes[0].bars[0].width), (0.0, 1.0));
    assert!(range.ticks(&CLOCK).len() <= 6);
}

#[test]
fn what_ended_yesterday_does_not_stretch_today() {
    let turns = [
        turn(
            1,
            "dev",
            owner("Codex", None),
            DAY - 5 * HOUR_MS,
            Some(DAY - HOUR_MS),
        ),
        turn(2, "dev", owner("Codex", None), at(14, 10), None),
    ];
    assert_eq!(Range::today(&turns, &CLOCK, at(16, 0)).start, at(14, 0));
}

#[test]
fn an_unused_day_still_shows_an_hour() {
    let range = Range::today(&[], &CLOCK, at(9, 30));
    assert_eq!(range.start, at(8, 0));
}

#[test]
fn just_after_midnight_the_evening_still_shows() {
    let turns = [turn(
        1,
        "dev",
        owner("Codex", None),
        DAY - 90 * MINUTE_MS,
        None,
    )];
    let range = Range::today(&turns, &CLOCK, at(0, 44));
    assert_eq!(range.start, DAY - 2 * HOUR_MS);
    assert_eq!(range.title(&CLOCK), "Last few hours");
    assert_eq!(
        Range::today(&turns, &CLOCK, at(4, 0)).title(&CLOCK),
        "Today"
    );
}

#[test]
fn close_turns_of_one_agent_are_one_bar() {
    let codex = || owner("Codex", Some(("store", "pay")));
    let turns = [
        turn(1, "dev", codex(), at(10, 0), Some(at(10, 5))),
        turn(2, "dev", codex(), at(10, 6), Some(at(10, 20))),
        // Another project of the same agent is another visit.
        turn(3, "dev", owner("Codex", None), at(10, 21), Some(at(10, 30))),
        turn(4, "dev", codex(), at(11, 0), Some(at(11, 10))),
    ];
    let range = Range::today(&turns, &CLOCK, at(12, 0));
    let lanes = lanes(&turns, &[machine("dev")], range, GroupBy::Machine);
    let ids: Vec<i64> = lanes[0].bars.iter().map(|bar| bar.id).collect();
    assert_eq!(ids, [1, 3, 4]);
    let first = &lanes[0].bars[0];
    assert_eq!((first.commands, first.ended_ms), (2, Some(at(10, 20))));
    assert_eq!(first.summary(), "2 commands");
    assert_eq!(first.times(&CLOCK), "10:00 to 10:20");
}

#[test]
fn every_machine_has_a_lane_and_deleted_ones_come_last() {
    let turns = [turn(
        1,
        "copy-1",
        owner("Codex", None),
        at(10, 0),
        Some(at(10, 5)),
    )];
    let range = Range::today(&turns, &CLOCK, at(12, 0));
    let lanes = lanes(
        &turns,
        &[machine("z-dev"), machine("dev")],
        range,
        GroupBy::Machine,
    );
    let shown: Vec<(&str, bool)> = lanes
        .iter()
        .map(|lane| (lane.title.as_str(), lane.machine.is_some()))
        .collect();
    assert_eq!(shown, [("z-dev", true), ("dev", true), ("copy-1", false)]);
    assert_eq!(lanes[2].subtitle.as_deref(), Some("Deleted"));
}

#[test]
fn projects_come_before_agents_without_one_and_you() {
    let turns = [
        turn(1, "dev", owner("You", None), at(9, 0), Some(at(9, 5))),
        turn(2, "dev", owner("Cursor", None), at(9, 10), Some(at(9, 20))),
        turn(
            3,
            "dev",
            owner("Codex", Some(("store", "pay"))),
            at(9, 30),
            Some(at(10, 0)),
        ),
        // The same worktree, at the same time, on another machine.
        turn(
            4,
            "qa",
            owner("Claude Code", Some(("store", "pay"))),
            at(9, 40),
            Some(at(9, 50)),
        ),
        turn(
            5,
            "dev",
            owner("Codex", Some(("api", "main"))),
            at(10, 5),
            None,
        ),
    ];
    let range = Range::today(&turns, &CLOCK, at(11, 0));
    let lanes = lanes(&turns, &[], range, GroupBy::Project);
    let titles: Vec<&str> = lanes.iter().map(|lane| lane.title.as_str()).collect();
    assert_eq!(titles, ["api", "store", NO_PROJECT, "You"]);
    assert_eq!(lanes[1].subtitle.as_deref(), Some("pay"));
    // Overlapping bars take a line each.
    assert_eq!(lanes[1].rows, 2);
    assert_eq!(lanes[0].bars[0].times(&CLOCK), "10:05 to now");
}

#[test]
fn a_moments_visit_stays_wide_enough_to_click() {
    let now = at(23, 0);
    let turns = [
        turn(1, "dev", owner("Codex", None), at(1, 0), Some(at(1, 0) + 1)),
        turn(2, "dev", owner("Cursor", None), now - 1, None),
    ];
    let range = Range::today(&turns, &CLOCK, now);
    let lanes = lanes(&turns, &[machine("dev")], range, GroupBy::Machine);
    for bar in &lanes[0].bars {
        assert!(bar.width >= MIN_SHARE && bar.left + bar.width <= 1.0);
    }
}

#[test]
fn how_a_turn_ended_is_said_in_plain_words() {
    let mut turns = [turn(
        1,
        "dev",
        owner("Codex", None),
        at(9, 0),
        Some(at(9, 5)),
    )];
    turns[0].end = Some(TurnEnd::Parked);
    turns[0].screenshots = 3;
    let range = Range::today(&turns, &CLOCK, at(11, 0));
    let lanes = lanes(&turns, &[], range, GroupBy::Machine);
    assert_eq!(
        lanes[0].bars[0].summary(),
        "1 command, 3 screenshots · You took over"
    );
}
