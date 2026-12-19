//! The credit estimate the chats draw from: what each model and thinking
//! level costs in plan credit, the last hour's use, and each chat session's
//! spend. Learned again on the background executor every few minutes from
//! the traces index and the credit ledger (`sheprd_traces::credit::learn`);
//! the UI thread only reads the last one.
// i18n: data

use crate::traces::service::Service;
use gpui::{App, Global, Task};
use sheprd_traces::credit::estimate::Estimate;
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

/// How often the estimate is learned again. Replies and reads arrive over
/// minutes; learning reads two weeks of rows.
const REFRESH: Duration = Duration::from_secs(2 * 60);
/// Short backoff while the traces index is still opening or migrating at
/// startup, so the first estimate does not wait a full refresh interval.
const RETRY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Credit {
    estimate: Option<Arc<Estimate>>,
    learning: Option<Task<()>>,
    next_attempt: Option<Instant>,
}

impl Global for Credit {}

/// The last estimate learned, if any.
pub(crate) fn estimate(cx: &App) -> Option<Arc<Estimate>> {
    cx.try_global::<Credit>()?.estimate.clone()
}

/// Learns the estimate again when it is due, one at a time; windows redraw
/// when it lands.
pub(crate) fn poll(cx: &mut App) {
    let now = Instant::now();
    let credit = cx.default_global::<Credit>();
    if credit.learning.is_some()
        || credit
            .next_attempt
            .is_some_and(|next_attempt| now < next_attempt)
    {
        return;
    }
    let Some(readers) = cx.try_global::<Service>().and_then(Service::read_pool) else {
        return;
    };
    let Some(path) = sheprd_traces::credit::path() else {
        return;
    };
    let learn = cx.background_executor().spawn(async move {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            });
        let ledger = sheprd_traces::credit::Ledger::open(&path, now)?;
        readers.with_read_only(|store| sheprd_traces::credit::learn(store, &ledger, now))
    });
    let task = cx.spawn(async move |cx| {
        let learned = learn.await;
        cx.update(|cx| {
            let credit = cx.default_global::<Credit>();
            credit.learning = None;
            let done = Instant::now();
            match learned {
                Ok(Some(estimate)) => {
                    credit.estimate = Some(Arc::new(estimate));
                    credit.next_attempt = Some(done + REFRESH);
                    cx.refresh_windows();
                }
                Ok(None) => {
                    credit.next_attempt = Some(done + RETRY);
                }
                Err(error) => {
                    credit.next_attempt = Some(done + REFRESH);
                    tracing::debug!("credit estimate: {error}");
                }
            }
        });
    });
    cx.default_global::<Credit>().learning = Some(task);
}

/// Shows `estimate` from now on, for tests and mockups.
#[cfg(any(test, feature = "integration-test"))]
pub(crate) fn set(estimate: Estimate, cx: &mut App) {
    cx.default_global::<Credit>().estimate = Some(Arc::new(estimate));
}
