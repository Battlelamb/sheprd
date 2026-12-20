//! A member that refuses this computer's changes for a full log, or stays
//! behind it sync after sync, counts as stuck until it catches up.
use super::super::{
    Link, Standing,
    stuck::{BEHIND, Stuck},
};
use std::time::{Duration, Instant};

fn member() -> Link {
    Link {
        standing: Standing::Member,
        ..Link::default()
    }
}

fn heads(head: &str) -> Vec<String> {
    vec![head.repeat(64)]
}

#[test]
fn a_member_that_refuses_a_push_for_a_full_log_is_stuck() {
    let mut link = member();
    let now = Instant::now();
    link.note_progress(&heads("a"), &heads("b"), Some(true), now);
    assert_eq!(link.stuck(), Some(Stuck::Full));

    // A sync that pushed nothing keeps what the last push found.
    link.note_progress(&heads("a"), &heads("b"), None, now);
    assert_eq!(link.stuck(), Some(Stuck::Full));

    // Level with this computer again: no longer stuck.
    link.note_progress(&heads("b"), &heads("b"), None, now);
    assert_eq!(link.stuck(), None);
}

#[test]
fn a_member_behind_sync_after_sync_is_stuck_past_the_limit() {
    let mut link = member();
    let start = Instant::now();
    link.last = Some(start);
    link.note_progress(&heads("a"), &heads("b"), Some(false), start);
    assert_eq!(link.stuck(), None);

    let later = start + BEHIND + Duration::from_secs(60);
    link.last = Some(later);
    link.note_progress(&heads("a"), &heads("c"), Some(false), later);
    assert_eq!(
        link.stuck(),
        Some(Stuck::Behind(BEHIND + Duration::from_secs(60)))
    );

    // Heads in another order are still level.
    let both = vec!["b".repeat(64), "c".repeat(64)];
    let reversed = vec!["c".repeat(64), "b".repeat(64)];
    link.note_progress(&both, &reversed, Some(false), later);
    assert_eq!(link.stuck(), None);
}

#[test]
fn only_members_count_as_stuck() {
    let mut link = Link {
        standing: Standing::Agent,
        ..Link::default()
    };
    link.note_progress(&heads("a"), &heads("b"), Some(true), Instant::now());
    assert_eq!(link.stuck(), None);
}
