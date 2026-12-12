use super::*;

#[core::prelude::v1::test]
fn with_nothing_running_the_plan_and_files_stay_open() {
    let folds = RailFolds::default();
    assert!(folds.is_open(RailSection::Plan, false));
    assert!(folds.is_open(RailSection::Changed, false));
}

#[core::prelude::v1::test]
fn running_work_keeps_the_plan_open_and_folds_files_to_a_line() {
    let folds = RailFolds::default();
    assert!(folds.is_open(RailSection::Plan, true));
    assert!(folds.is_open(RailSection::Subagents, true));
    assert!(folds.is_open(RailSection::Shells, true));
    assert!(!folds.is_open(RailSection::Changed, true));
}

#[core::prelude::v1::test]
fn pull_requests_stay_where_the_user_left_them_across_commands() {
    let mut folds = RailFolds::default();
    let section = RailSection::PullRequests;
    let mut now = Instant::now();
    folds.follow(false, now);
    for (click, open) in [(false, true), (true, false), (true, true)] {
        if click {
            folds.toggle(section, false, now);
        }
        for busy in [true, false] {
            folds.follow(busy, now);
            assert_eq!(folds.is_open(section, busy), open);
            now += std::time::Duration::from_millis(300);
            assert_eq!(folds.shown(section, busy, now), if open { 1. } else { 0. });
        }
    }
}

#[core::prelude::v1::test]
fn a_click_outlasts_the_work_changing() {
    let now = Instant::now();
    let mut folds = RailFolds::default();
    folds.toggle(RailSection::Changed, true, now);
    assert!(
        folds.is_open(RailSection::Changed, true),
        "opened while busy"
    );
    assert!(folds.is_open(RailSection::Changed, false));
    folds.toggle(RailSection::Changed, false, now);
    assert!(
        !folds.is_open(RailSection::Changed, false),
        "closed while idle"
    );
}

#[core::prelude::v1::test]
fn a_click_moves_from_where_the_section_stood() {
    let now = Instant::now();
    let mut folds = RailFolds::default();
    folds.toggle(RailSection::Shells, true, now);
    assert!(folds.moving(now));
    assert!(
        folds.shown(RailSection::Shells, true, now) > 0.9,
        "closing from open"
    );
}

#[core::prelude::v1::test]
fn what_ended_starts_folded_away_for_each_section_alone() {
    let now = Instant::now();
    let mut folds = RailFolds::default();
    assert!(!folds.ended_is_open(RailSection::Subagents));
    folds.toggle_ended(RailSection::Subagents, now);
    assert!(folds.ended_is_open(RailSection::Subagents));
    assert!(!folds.ended_is_open(RailSection::Shells));
}

#[core::prelude::v1::test]
fn work_starting_folds_changed_files_as_a_click_would() {
    let now = Instant::now();
    let mut folds = RailFolds::default();
    folds.follow(false, now);
    assert!(!folds.moving(now), "the first look sets where it stands");
    assert_eq!(folds.shown(RailSection::Changed, false, now), 1.);
    folds.follow(true, now);
    assert!(folds.moving(now));
    assert!(
        folds.shown(RailSection::Changed, true, now) > 0.9,
        "it folds from open rather than vanishing"
    );
    let later = now + std::time::Duration::from_secs(5);
    assert!(!folds.moving(later));
    assert_eq!(folds.shown(RailSection::Changed, true, later), 0.);
    folds.follow(true, later);
    assert!(!folds.moving(later), "the same state moves nothing");
}

#[core::prelude::v1::test]
fn a_click_during_an_automatic_fold_moves_from_where_it_is() {
    let now = Instant::now();
    let mut folds = RailFolds::default();
    folds.follow(false, now);
    folds.follow(true, now);
    folds.toggle(RailSection::Changed, true, now);
    assert!(folds.is_open(RailSection::Changed, true));
    assert!(
        folds.shown(RailSection::Changed, true, now) > 0.9,
        "reopens from nearly open"
    );
}
