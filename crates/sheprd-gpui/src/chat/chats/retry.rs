//! How long a chat waits before connecting again after a failure, and when
//! a live connection has stayed healthy long enough to clear past failures.

use super::super::{Error, Route};
use super::{ChatPane, diagnostics};
use std::time::{Duration, Instant};

const FIRST: Duration = Duration::from_millis(250);
/// The longest wait for a chat on this machine: its socket is cheap to try.
const LAST_LOCAL: Duration = Duration::from_secs(5);
/// The longest wait for a chat on another machine. Each attempt may cost a
/// login there, and through a relay a dial its rate limit counts, so a
/// window full of chats that cannot reach their host must not retry every
/// few seconds.
const LAST_REMOTE: Duration = Duration::from_secs(30);
/// How long a live connection must stay up without error before consecutive
/// failures clear; a link that greets and immediately breaks keeps backing off.
pub(in crate::chat) const HEALTHY_AFTER: Duration = Duration::from_secs(2);

/// The wait after `failures` failures in a row, doubling from [`FIRST`].
pub(super) fn delay(route: &Route, failures: u32) -> Duration {
    let last = match route {
        Route::Local => LAST_LOCAL,
        Route::Remote(_) | Route::Ssh(_) => LAST_REMOTE,
    };
    FIRST.saturating_mul(1 << failures.min(8)).min(last)
}

/// Whether a connection live since `since` has stayed healthy long enough to
/// clear consecutive reconnect failures at `now`.
pub(super) fn healthy(since: Instant, now: Instant) -> bool {
    now.saturating_duration_since(since) >= HEALTHY_AFTER
}

impl ChatPane {
    /// Records that the current connection is live at `now`, clearing past
    /// failures once it has stayed healthy for [`HEALTHY_AFTER`].
    pub(super) fn note_live(&mut self, now: Instant) {
        let since = *self.live_since.get_or_insert(now);
        if healthy(since, now) {
            self.failures = 0;
        }
    }

    pub(super) fn fail(&mut self, error: &Error, now: Instant) {
        let before_live_ms = self
            .dialed
            .take()
            .map(|(at, _)| super::super::millis_since(at));
        diagnostics::ended(self, error, before_live_ms);
        if self
            .live_since
            .take()
            .is_some_and(|since| healthy(since, now))
        {
            self.failures = 0;
        }
        self.link = None;
        self.syncing = false;
        self.loading_since = None;
        self.loading_shown = false;
        self.session.lost(error);
        self.menu = None;
        self.menu_search = None;
        self.shortcuts.set(false, crate::motion::now(), false);
        self.drafts_menu.set(false, crate::motion::now(), false);
        if error.permanent()
            || (self.target.existing.is_some()
                && matches!(error, Error::Bye(sheprd_chat_protocol::ByeReason::Exiting)))
        {
            self.permanent = true;
            return;
        }
        // A stream that stopped fitting is fetched again at once, as a
        // snapshot; anything else backs off.
        let delay = if error.desynced() {
            Duration::ZERO
        } else {
            self.failures = self.failures.saturating_add(1);
            delay(&self.target.route, self.failures)
        };
        self.retry_at = Some(now + delay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_chats_retry_within_seconds() {
        assert_eq!(delay(&Route::Local, 1), Duration::from_millis(500));
        assert_eq!(delay(&Route::Local, 20), LAST_LOCAL);
    }

    #[test]
    fn remote_chats_back_off_further() {
        let ssh = Route::Ssh("devbox".into());
        assert_eq!(delay(&ssh, 1), Duration::from_millis(500));
        assert_eq!(delay(&ssh, 5), Duration::from_secs(8));
        assert_eq!(delay(&ssh, 7), LAST_REMOTE);
        assert_eq!(delay(&ssh, u32::MAX), LAST_REMOTE);
    }

    #[test]
    fn live_connection_must_outlast_healthy_after_to_clear_failures() {
        let since = Instant::now();
        assert!(!healthy(since, since));
        assert!(!healthy(
            since,
            since + HEALTHY_AFTER - Duration::from_millis(1)
        ));
        assert!(healthy(since, since + HEALTHY_AFTER));
    }
}
