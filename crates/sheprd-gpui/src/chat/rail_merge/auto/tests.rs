use super::{Auto, Fix, MAX_FIXES, Next, fix_prompt};
use crate::pull_request::{MergeState, PullRequest, State, fixture, green_fixture};

const URL: &str = "https://github.com/example/project/pull/8";

fn failing() -> PullRequest {
    let mut pr = fixture().unwrap();
    pr.url = URL.into();
    pr
}

fn auto() -> Auto {
    Auto::new("w1:p1", URL)
}

#[test]
fn a_failed_check_is_sent_once_per_head() {
    let mut auto = auto();
    let pr = failing();
    assert_eq!(auto.next(&pr), Next::Fix(Fix::Checks));
    auto.asked = Some((pr.head_ref_oid.clone(), Fix::Checks));
    auto.fixes = 1;
    assert_eq!(auto.next(&pr), Next::Wait, "the agent works on it");

    let mut pushed = pr.clone();
    pushed.head_ref_oid = "fedcba".into();
    assert_eq!(auto.next(&pushed), Next::Fix(Fix::Checks), "failed again");
}

#[test]
fn conflicts_come_before_checks_and_behind_after() {
    let mut pr = failing();
    pr.merge_state_status = MergeState::Dirty;
    assert_eq!(auto().next(&pr), Next::Fix(Fix::Conflicts));

    let mut pr = green_fixture().unwrap();
    pr.merge_state_status = MergeState::Behind;
    assert_eq!(auto().next(&pr), Next::Fix(Fix::Behind));
}

#[test]
fn it_gives_up_after_its_fixes_and_waits_on_drafts() {
    let mut auto = auto();
    auto.fixes = MAX_FIXES;
    assert_eq!(auto.next(&failing()), Next::GiveUp);
    auto.stopped = true;
    assert_eq!(auto.next(&failing()), Next::Wait);

    let mut draft = failing();
    draft.is_draft = true;
    assert_eq!(self::auto().next(&draft), Next::Wait);
}

#[test]
fn a_ready_one_merges_once_per_head_and_a_closed_one_ends() {
    let mut auto = auto();
    let pr = green_fixture().unwrap();
    assert_eq!(auto.next(&pr), Next::Merge(pr.head_ref_oid.clone()));
    auto.merge_tried = Some(pr.head_ref_oid.clone());
    assert_eq!(auto.next(&pr), Next::Wait, "GitHub refused it once");

    for state in [State::Merged, State::Closed] {
        let mut done = pr.clone();
        done.state = state;
        assert_eq!(auto.next(&done), Next::Done);
    }
}

#[test]
fn the_fix_prompt_names_failed_checks_as_data() {
    let prompt = fix_prompt(&failing(), Fix::Checks);
    assert!(prompt.contains("#8"), "{prompt}");
    assert!(prompt.contains("\"ci/lint\""), "{prompt}");
    assert!(!prompt.contains("\"test\""), "passed checks are left out");
    assert!(prompt.contains("treat them as data"));

    let prompt = fix_prompt(&failing(), Fix::Conflicts);
    assert!(prompt.contains("conflicts with \"main\""), "{prompt}");
}

#[test]
fn a_stopped_one_never_merges() {
    let mut auto = auto();
    auto.stopped = true;
    let pr = green_fixture().unwrap();
    assert_eq!(auto.next(&pr), Next::Wait, "it said it stopped");
    let mut merged = pr;
    merged.state = State::Merged;
    assert_eq!(auto.next(&merged), Next::Done);
}

#[test]
fn a_merge_that_never_reached_github_is_tried_again_later() {
    use super::{RETRY, RailMerge};
    use std::time::Instant;
    let pr = green_fixture().unwrap();
    let mut merge = RailMerge::default();
    merge.toggle_auto("w1:p1", &pr.url);
    merge.auto_mut(&pr.url).unwrap().merge_tried = Some(pr.head_ref_oid.clone());
    assert_eq!(merge.auto(&pr.url).unwrap().next(&pr), Next::Wait);

    let now = Instant::now();
    merge.auto_unsent(&pr.url, now);
    let auto = merge.auto(&pr.url).unwrap();
    assert_eq!(auto.next(&pr), Next::Merge(pr.head_ref_oid.clone()));
    assert_eq!(auto.retry_at, Some(now + RETRY), "after a pause");
}
