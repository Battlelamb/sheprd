//! Failed orchestrator runs: which section opens one, and which still show.

use super::at;
use crate::{
    overview::runs::{RECENT, panel_of, panel_of_key, shown},
    sidebar::ActivityPanel,
};
use std::collections::HashSet;

#[test]
fn a_run_opens_the_section_that_lists_its_item() {
    assert_eq!(
        panel_of("pr/2029", false, false),
        ActivityPanel::PullRequests
    );
    assert_eq!(panel_of("2029", true, false), ActivityPanel::PullRequests);
    assert_eq!(panel_of("sheprd-42", false, true), ActivityPanel::Tasks);
    assert_eq!(panel_of("2029", false, false), ActivityPanel::Issues);
}

#[test]
fn a_run_that_failed_long_ago_or_was_dismissed_is_not_shown() {
    let none = HashSet::new();
    let now = at(RECENT.as_secs() * 2);
    assert!(shown("fresh", at(RECENT.as_secs() * 2 - 60), now, &none));
    assert!(!shown("stale", at(0), now, &none));
    let dismissed = HashSet::from(["fresh".to_owned()]);
    assert!(!shown(
        "fresh",
        at(RECENT.as_secs() * 2 - 60),
        now,
        &dismissed
    ));
}

#[test]
fn a_run_dated_after_the_clock_is_still_shown() {
    assert!(shown("ahead", at(100), at(10), &HashSet::new()));
}

#[test]
fn a_run_whose_item_is_no_longer_listed_opens_by_its_key() {
    assert_eq!(
        panel_of_key("github:github.com:sheprd-labs/sheprd:pr/2029"),
        ActivityPanel::PullRequests
    );
    assert_eq!(
        panel_of_key("beads:local:sheprd:sheprd-42"),
        ActivityPanel::Tasks
    );
    assert_eq!(
        panel_of_key("github:github.com:sheprd-labs/sheprd:2029"),
        ActivityPanel::Issues
    );
    assert_eq!(panel_of_key("not a key"), ActivityPanel::Issues);
}
