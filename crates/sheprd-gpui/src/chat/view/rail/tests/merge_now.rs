//! What the merge controls under the branch's own pull request say, and
//! when they show.

use super::super::merge_now::{has_controls, merge_label, why_not_ready};
use crate::pull_request::{MergeState, State, fixture, green_fixture};

#[core::prelude::v1::test]
fn a_base_with_a_merge_queue_is_queued_rather_than_merged() {
    let mut pr = green_fixture().unwrap();
    assert_eq!(merge_label(&pr), "Merge now");
    pr.merge_queue = true;
    assert_eq!(merge_label(&pr), "Add to merge queue");
}

#[core::prelude::v1::test]
fn a_queued_merged_or_closed_one_has_no_controls() {
    let mut pr = green_fixture().unwrap();
    assert!(has_controls(&pr, false));
    pr.is_in_merge_queue = true;
    assert!(!has_controls(&pr, false), "GitHub's queue merges it");
    assert!(
        has_controls(&pr, true),
        "merge when ready can still be turned off"
    );
    for state in [State::Merged, State::Closed] {
        let mut done = green_fixture().unwrap();
        done.state = state;
        assert!(!has_controls(&done, true));
    }
}

#[core::prelude::v1::test]
fn a_disabled_merge_says_why() {
    let mut pr = fixture().unwrap();
    assert_eq!(why_not_ready(&pr), "1 check failed");
    pr.merge_state_status = MergeState::Dirty;
    assert_eq!(why_not_ready(&pr), "Conflicts with \u{2068}main\u{2069}");
    pr.is_draft = true;
    assert_eq!(why_not_ready(&pr), "Draft");

    let mut pending = green_fixture().unwrap();
    pending.merge_state_status = MergeState::Blocked;
    assert_eq!(why_not_ready(&pending), "Blocked by the branch's rules");
}
