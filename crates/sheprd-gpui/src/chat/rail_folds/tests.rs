use super::*;
use std::time::Duration;

#[test]
fn a_section_takes_the_saved_choice_only_when_it_first_appears() {
    let first = RailFolds::default();
    let second = RailFolds::default();
    let now = Instant::now();
    for &section in RailSection::ALL {
        assert!(first.section(section, true).is_open());
        assert!(!second.section(section, false).is_open());
        assert_eq!(first.section(section, false).shown(now), 1.);
        assert_eq!(second.section(section, true).shown(now), 0.);
    }
    assert!(!first.moving(now));
    assert!(!second.moving(now));
}

#[test]
fn a_click_changes_the_default_for_new_sections_without_moving_other_chats() {
    let mut first = RailFolds::default();
    let mut second = RailFolds::default();
    let section = RailSection::PullRequests;
    let now = Instant::now();
    assert!(first.section(section, true).is_open());
    let saved = first.toggle(section, now);
    assert!(!saved);
    assert!(!second.section(section, saved).is_open());
    let saved = second.toggle(section, now);
    assert!(saved);
    assert!(!first.section(section, saved).is_open());
    assert!(second.section(section, saved).is_open());
    assert!(RailFolds::default().section(section, saved).is_open());
}

#[test]
fn a_second_click_reverses_the_animation_from_its_current_position() {
    let mut folds = RailFolds::default();
    let now = Instant::now();
    let section = RailSection::Changed;
    assert!(!folds.toggle(section, now));
    assert!(folds.moving(now));
    let halfway = now + Duration::from_millis(50);
    let shown = folds.section(section, true).shown(halfway);
    assert!(shown > 0. && shown < 1.);
    assert!(folds.toggle(section, halfway));
    assert!((folds.section(section, false).shown(halfway) - shown).abs() < 0.001);
    let later = now + Duration::from_secs(1);
    assert_eq!(folds.section(section, false).shown(later), 1.);
    assert!(!folds.moving(later));
}

#[test]
fn what_ended_starts_folded_away_for_each_section_alone() {
    let now = Instant::now();
    let mut folds = RailFolds::default();
    assert!(!folds.ended_is_open(RailSection::Subagents));
    folds.toggle_ended(RailSection::Subagents, now);
    assert!(folds.ended_is_open(RailSection::Subagents));
    assert!(!folds.ended_is_open(RailSection::Shells));
}
