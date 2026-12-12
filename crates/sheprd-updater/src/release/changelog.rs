//! What each published release changed in this app, for the App Updates
//! dialog. A beta's notes list everything since the last stable release
//! (`scripts/release/generate-changelog.sh`), so consecutive betas repeat each
//! other: a release's own changes are its notes less those of every older one.
//!
//! Notes come from GitHub and no signature covers them, so they are text to
//! show and nothing more.

use super::{
    Error, HISTORY_LIMIT, HISTORY_MAX_PAGES, HISTORY_URL, Release, RequestProfile, Result,
    UpdateChannel, page_url, parse_history, read_bounded, repository, request_exact,
};
use std::{collections::HashSet, sync::atomic::AtomicBool};

/// How many releases are listed, newest first.
const LISTED: usize = 20;
/// Once this many are known, no further page is asked for: each is over a
/// megabyte, most of it Android releases' files.
const ENOUGH: usize = 8;
/// The most changes one release lists. A stable release can fold in months.
const MAX_CHANGES: usize = 200;
/// The longest change shown; commit subjects are far shorter.
const MAX_CHARS: usize = 300;
/// Commit scopes of what is not this app: the phone apps, the site, and the
/// release tooling.
const ELSEWHERE: &[&str] = &[
    // keep-sorted start
    "android", "ci", "docs", "ios", "mobile", "release", "runners", "site",
    "website",
    // keep-sorted end
];

/// The section of the notes a change is listed under, in the order shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeKind {
    Added,
    Changed,
    Fixed,
    Security,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub text: String,
}

/// One published release and what it alone changed in this app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseChanges {
    /// The calendar version, without `v`.
    pub version: String,
    pub beta: bool,
    /// When GitHub published it, in Unix seconds.
    pub published: Option<i64>,
    pub changes: Vec<Change>,
    /// Changes past the most one release lists.
    pub omitted: usize,
}

/// Whether `version` names a published build, not a local one.
pub fn is_release(version: &str) -> bool {
    super::parse_version(version).is_some()
}

/// Whether `version` is a later release than `other`; never for a local
/// build, which has no calendar version.
pub fn is_newer(version: &str, other: &str) -> bool {
    super::parse_version(version)
        .zip(super::parse_version(other))
        .is_some_and(|(version, other)| version > other)
}

/// The newest releases of `channel`, newest first. Blocking: run it on a
/// worker thread.
pub fn release_changes(channel: UpdateChannel, cancel: &AtomicBool) -> Result<Vec<ReleaseChanges>> {
    collect(channel, |url, limit| {
        repository::fetch(url, |url| {
            read_bounded(
                request_exact(url, RequestProfile::Metadata, cancel)?
                    .into_body()
                    .into_reader(),
                limit,
                cancel,
            )
        })
    })
}

/// Injects only the transport, so tests run the real paging and comparison.
fn collect(
    channel: UpdateChannel,
    mut fetch: impl FnMut(&str, usize) -> Result<Vec<u8>>,
) -> Result<Vec<ReleaseChanges>> {
    let mut releases: Vec<((u64, u64), Release)> = Vec::new();
    let mut ended = false;
    for page in 1..=HISTORY_MAX_PAGES {
        let listing = match fetch(&page_url(HISTORY_URL, page), HISTORY_LIMIT)
            .and_then(|bytes| parse_history(&bytes))
        {
            Ok(listing) => listing,
            // What earlier pages listed is still worth showing.
            Err(_) if !releases.is_empty() => break,
            Err(error) => return Err(error),
        };
        ended = listing.is_empty();
        // GitHub lists a day's releases by tag as text, so `.99` comes before
        // `.131` and one day can span pages: a day is whole only once a page
        // reaches an earlier one.
        let mut earliest_day = u64::MAX;
        for release in listing {
            let Some(version) = release.published() else {
                continue;
            };
            earliest_day = earliest_day.min(version.0);
            // A stable release's notes already hold its betas' changes; a
            // release published meanwhile moves the pages along.
            if (channel == UpdateChannel::Beta || !release.prerelease)
                && releases.iter().all(|(known, _)| *known != version)
            {
                releases.push((version, release));
            }
        }
        if ended || whole(&mut releases, earliest_day) {
            break;
        }
    }
    if releases.is_empty() {
        return Err(Error::NoPublishedRelease);
    }
    releases.sort_by_key(|(version, _)| *version);
    let mut known = HashSet::new();
    let mut listed = Vec::with_capacity(releases.len());
    for (index, (_, release)) in releases.into_iter().enumerate() {
        let beta = release.prerelease;
        let changes = own_changes(release, &mut known);
        // Nothing older was read to tell which of an oldest beta's notes are
        // its own, so it serves only to compare the next one with.
        if index > 0 || ended || !beta {
            listed.push(changes);
        }
    }
    listed.reverse();
    listed.truncate(LISTED);
    Ok(listed)
}

/// Whether more than [`ENOUGH`] releases are known, one more than enough for
/// the oldest to be compared with, and every day down to that one's has been
/// read in full, the last page having reached `earliest_day`.
fn whole(releases: &mut [((u64, u64), Release)], earliest_day: u64) -> bool {
    releases.sort_by_key(|(version, _)| std::cmp::Reverse(*version));
    releases
        .get(ENOUGH)
        .is_some_and(|((day, _), _)| earliest_day < *day)
}

/// `release`'s changes that no older release listed, adding all of its own
/// to `known`.
fn own_changes(release: Release, known: &mut HashSet<String>) -> ReleaseChanges {
    let body = release.body.unwrap_or_default();
    let mut kind = None;
    let mut changes = Vec::new();
    for line in body.lines() {
        if let Some(heading) = line.strip_prefix('#') {
            kind = match heading.trim_start_matches('#').trim() {
                "Added" => Some(ChangeKind::Added),
                "Changed" => Some(ChangeKind::Changed),
                "Fixed" => Some(ChangeKind::Fixed),
                "Security" => Some(ChangeKind::Security),
                _ => None,
            };
            continue;
        }
        let Some((kind, line)) = kind.zip(line.strip_prefix("- ")) else {
            continue;
        };
        if !known.insert(line.trim().to_owned()) {
            continue;
        }
        let Some(text) = in_this_app(line) else {
            continue;
        };
        changes.push(Change { kind, text });
    }
    // Notes that fold in several tags repeat each heading.
    changes.sort_by_key(|change| change.kind);
    let omitted = changes.len().saturating_sub(MAX_CHANGES);
    changes.truncate(MAX_CHANGES);
    ReleaseChanges {
        version: release.version.trim_start_matches('v').to_owned(),
        beta: release.prerelease,
        published: release
            .published_at
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok())
            .map(|at| at.timestamp()),
        changes,
        omitted,
    }
}

/// A change's words without its `[scope]` and pull request number, or `None`
/// when its scope is not this app.
fn in_this_app(line: &str) -> Option<String> {
    let (breaking, line) = match line.trim().strip_prefix("**BREAKING:** ") {
        Some(rest) => ("BREAKING: ", rest),
        None => ("", line.trim()),
    };
    let text = match line
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "))
    {
        Some((scope, _)) if ELSEWHERE.contains(&scope) => return None,
        Some((_, text)) => text,
        None => line,
    };
    let text = text
        .rsplit_once(" (#")
        .filter(|(_, number)| {
            number
                .strip_suffix(')')
                .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .map_or(text, |(text, _)| text);
    (!text.is_empty()).then(|| {
        breaking
            .chars()
            .chain(text.chars())
            .filter(|character| !character.is_control())
            .take(MAX_CHARS)
            .collect()
    })
}

#[cfg(test)]
mod tests;
