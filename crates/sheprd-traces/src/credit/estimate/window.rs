//! Picking a provider's local plan-read account and activity window for
//! fitting, last-hour usage, and the 24-hour bars.

use super::WINDOW;
use crate::credit::PlanRead;
use std::collections::HashMap;

/// Maximum window length treated as a session (5-hour) window when a provider
/// names its session window instead of using [`WINDOW`].
const MAX_SESSION_S: i64 = 6 * 3600;

/// The most recent local account reported for `provider`, preferring the
/// session window when present.
pub(super) fn latest_account(provider: &str, reads: &[PlanRead]) -> Option<Option<String>> {
    reads
        .iter()
        .rev()
        .find(|read| read.provider == provider && read.window == WINDOW && read.host == "local")
        .or_else(|| {
            reads.iter().rev().find(|read| {
                read.provider == provider && read.host == "local" && is_short_session_window(read)
            })
        })
        .or_else(|| {
            reads
                .iter()
                .rev()
                .find(|read| read.provider == provider && read.host == "local")
        })
        .map(|read| read.account.clone())
}

/// The provider's 5-hour session window reads: exact `"session"` first, else
/// the fullest named window with a session-scale length (`<= 6h`, such as
/// Antigravity's per-group 5-hour windows).
pub(super) fn session_reads<'a>(
    provider: &str,
    account: Option<&Option<String>>,
    reads: &'a [PlanRead],
) -> Vec<&'a PlanRead> {
    let matches = |read: &&PlanRead| {
        read.provider == provider
            && read.host == "local"
            && account.is_none_or(|account| &read.account == account)
    };
    let exact: Vec<&PlanRead> = reads
        .iter()
        .filter(|read| matches(read) && read.window == WINDOW)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let Some(chosen) = pick_named_window(
        reads
            .iter()
            .filter(|read| matches(read) && is_short_session_window(read)),
    ) else {
        return Vec::new();
    };
    reads
        .iter()
        .filter(|read| matches(read) && read.window == chosen)
        .collect()
}

/// The window whose rises feed last-hour and 24-hour activity bars. Uses
/// [`session_reads`] when available; for plan-read-only providers with no
/// 5-hour window (for example Copilot's monthly premium quota), falls back to
/// the shortest-cadence recurring window.
pub(super) fn activity_reads<'a>(
    provider: &str,
    account: Option<&Option<String>>,
    reads: &'a [PlanRead],
    session: &[&'a PlanRead],
    has_replies: bool,
) -> Vec<&'a PlanRead> {
    if !session.is_empty() || has_replies {
        return session.to_vec();
    }
    let matches = |read: &&PlanRead| {
        read.provider == provider
            && read.host == "local"
            && account.is_none_or(|account| &read.account == account)
    };
    let Some(chosen) = pick_named_window(reads.iter().filter(matches)) else {
        return Vec::new();
    };
    reads
        .iter()
        .filter(|read| matches(read) && read.window == chosen)
        .collect()
}

fn is_short_session_window(read: &PlanRead) -> bool {
    read.length_s
        .is_some_and(|seconds| seconds > 0 && seconds <= MAX_SESSION_S)
}

/// Picks the best window name from `reads`: shortest known cadence first, then
/// highest latest `used`, then newest timestamp, then window name.
fn pick_named_window<'a>(reads: impl Iterator<Item = &'a PlanRead>) -> Option<&'a str> {
    let mut latest: HashMap<&'a str, &'a PlanRead> = HashMap::new();
    for read in reads {
        latest.insert(read.window.as_str(), read);
    }
    latest
        .into_iter()
        .min_by(|(name_a, a), (name_b, b)| {
            let len_a = a.length_s.filter(|&s| s > 0).unwrap_or(i64::MAX);
            let len_b = b.length_s.filter(|&s| s > 0).unwrap_or(i64::MAX);
            len_a
                .cmp(&len_b)
                .then_with(|| b.used.total_cmp(&a.used))
                .then_with(|| b.at.cmp(&a.at))
                .then_with(|| name_a.cmp(name_b))
        })
        .map(|(name, _)| name)
}
