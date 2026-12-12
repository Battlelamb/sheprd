//! The Usage section's You page: the person's own use, folded from the
//! traces index (prompts, hours, streaks, devices) with what the app
//! counted itself (clicks, keys, pointer, commands), read off the UI thread
//! at most once a minute, or when the span changes. The summary shown stays
//! until the next one arrives, so switching never blanks the page.

use crate::{
    SheprdWindow,
    capacity::{Page, View},
    traces::service::Service,
};
use gpui::{Context, Task};
use sheprd_traces::habits::{
    Query, Range, Summary,
    counts::{Counts, Day, POINTS_PER_METER},
};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod draw;
#[cfg(feature = "integration-test")]
pub(crate) mod native;
mod parts;
mod picker;
mod share;

/// How often a page left open reads again.
const REFRESH: Duration = Duration::from_secs(60);

/// What the page shows and what it is reading.
#[derive(Default)]
pub(crate) struct You {
    pub summary: Option<Arc<Summary>>,
    pub error: Option<String>,
    /// The day of the chart under the pointer.
    pub hovered: Option<usize>,
    read: Option<Task<()>>,
    /// What the last read was for and when it ended, whether it succeeded
    /// or failed, so a failing read waits as long as a good one.
    attempted: Option<(Range, Instant)>,
    /// Drawing the share card, while it lasts.
    sharing: Option<Task<()>>,
    /// The share picker, while open.
    picker: Option<picker::Picker>,
    /// The design last shared, marked in the picker next time.
    design: sheprd_traces::habits::card::Design,
    /// What this app had saved when the summary's counts were read; what it
    /// saved since is added on top until the next read includes it.
    seen: Day,
}

impl You {
    pub(crate) fn updating(&self) -> bool {
        self.read.is_some()
    }

    /// Shows `summary` as if just read for `range`, for native captures
    /// that must not read a person's sessions.
    #[cfg(feature = "integration-test")]
    pub(crate) fn fixture(&mut self, summary: Arc<Summary>, range: Range) {
        self.summary = Some(summary);
        self.attempted = Some((range, Instant::now() + Duration::from_secs(24 * 3600)));
        self.read = None;
    }
}

/// Whether `range` should be read now, given the last read that ended.
fn due(attempted: Option<&(Range, Instant)>, range: Range, now: Instant) -> bool {
    attempted.is_none_or(|(last, at)| *last != range || now.duration_since(*at) >= REFRESH)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// The viewer's offset from UTC, so days start at local midnight.
fn offset_ms() -> i64 {
    i64::from(chrono::Local::now().offset().local_minus_utc()) * 1000
}

/// `summary` with the app's saved counts for its span, read off the UI
/// thread, and what of this app's counts they already hold. Counts that do
/// not read leave the app's numbers empty.
fn with_counts(mut summary: Summary, query: &Query) -> (Summary, Day) {
    let Some(path) = Counts::path() else {
        return (summary, Day::default());
    };
    let (counts, seen) = crate::habits::load(&path);
    if let Some(counts) = counts {
        summary.app = counts.totals(&query.date(query.since), &query.date(query.until));
    }
    (summary, seen)
}

impl SheprdWindow {
    pub(crate) fn usage_you_shown(&self) -> bool {
        self.machines.view.page == Page::You
    }

    /// Reads the summary when the page is new, its span changed, or a
    /// minute passed; one read at a time.
    pub(crate) fn poll_usage_you(&mut self, cx: &mut Context<Self>) {
        let range = self.machines.view.you_span;
        let you = &self.usage_you;
        if you.read.is_some() || !due(you.attempted.as_ref(), range, Instant::now()) {
            return;
        }
        let Some(readers) = cx.try_global::<Service>().and_then(Service::read_pool) else {
            return;
        };
        let query = Query::ending(range, now_ms(), offset_ms(), None);
        let read = cx.background_executor().spawn(async move {
            readers
                .with_read_only(|store| store.habits(&query))
                .map(|summary| {
                    with_counts(summary.unwrap_or_else(|| Summary::empty(&query)), &query)
                })
        });
        self.usage_you.read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let you = &mut this.usage_you;
                you.read = None;
                you.attempted = Some((range, Instant::now()));
                match result {
                    Ok((summary, seen)) => {
                        if you.summary.as_ref().map(|shown| shown.range) != Some(range) {
                            you.hovered = None;
                        }
                        you.summary = Some(Arc::new(summary));
                        you.seen = seen;
                        you.error = None;
                    }
                    Err(error) => you.error = Some(error.to_string()),
                }
                // The span changed while this one was read.
                if this.usage_you_shown() {
                    this.poll_usage_you(cx);
                }
                cx.notify();
            });
        }));
    }

    /// Reads the summary again now, as the Refresh button asks.
    pub(super) fn refresh_usage_you(&mut self, cx: &mut Context<Self>) {
        self.usage_you.attempted = None;
        if self.usage_you_shown() {
            self.poll_usage_you(cx);
        }
    }

    pub(super) fn set_usage_you_span(&mut self, you_span: Range, cx: &mut Context<Self>) {
        let view = self.machines.view;
        self.set_machines_view(View { you_span, ..view }, cx);
        self.poll_usage_you(cx);
    }

    pub(super) fn hover_usage_you_day(&mut self, day: Option<usize>, cx: &mut Context<Self>) {
        if self.usage_you.hovered != day {
            self.usage_you.hovered = day;
            cx.notify();
        }
    }
}

/// The app's counts with what it saved after they were read (`seen` is
/// what it had saved by then) and what it counted since it last saved, so a
/// click shows at once and never drops when the minute's save lands
/// between two reads.
pub(super) fn app_now(summary: &Summary, seen: &Day) -> sheprd_traces::habits::counts::Totals {
    let saved = crate::habits::saved();
    let pending = crate::habits::pending();
    with_unread(summary.app.clone(), &saved, seen, &pending)
}

fn with_unread(
    mut app: sheprd_traces::habits::counts::Totals,
    saved: &Day,
    seen: &Day,
    pending: &Day,
) -> sheprd_traces::habits::counts::Totals {
    app.clicks += saved.clicks.saturating_sub(seen.clicks) + pending.clicks;
    app.keys += saved.keys.saturating_sub(seen.keys) + pending.keys;
    app.shortcuts += saved.shortcuts.saturating_sub(seen.shortcuts) + pending.shortcuts;
    app.pointer_meters +=
        ((saved.pointer - seen.pointer).max(0.) + pending.pointer) / POINTS_PER_METER;
    if app.since.is_none() && !(pending.is_empty() && saved.is_empty()) {
        app.since = Some(chrono::Local::now().date_naive().to_string());
    }
    app
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_read_waits_as_long_as_a_good_one() {
        let now = Instant::now();
        assert!(due(None, Range::Month, now));
        let just = (Range::Month, now);
        assert!(!due(Some(&just), Range::Month, now));
        assert!(due(Some(&just), Range::Month, now + REFRESH));
        assert!(due(Some(&just), Range::Year, now));
    }

    #[test]
    fn counts_saved_after_a_read_stay_until_the_next_one() {
        let read = sheprd_traces::habits::counts::Totals {
            since: Some("2026-12-09".into()),
            clicks: 100,
            ..Default::default()
        };
        // 10 clicks were saved before the read, so it holds them; 5 more
        // were saved since, and 2 are waiting to be saved.
        let seen = Day {
            clicks: 10,
            ..Day::default()
        };
        let saved = Day {
            clicks: 15,
            ..Day::default()
        };
        let pending = Day {
            clicks: 2,
            ..Day::default()
        };
        assert_eq!(
            with_unread(read.clone(), &saved, &seen, &pending).clicks,
            107
        );
        // The next read holds all 15: nothing is added twice.
        let next = sheprd_traces::habits::counts::Totals {
            clicks: 105,
            ..read
        };
        assert_eq!(
            with_unread(next, &saved, &saved, &Day::default()).clicks,
            105
        );
    }
}
