//! Where a phone's question waits for Sheprd, which alone reads the
//! checkouts and keeps Herdr 2 tabs' layouts: the daemon cannot call it, so
//! Sheprd takes what is queued here and answers each by id. Bounded, and a
//! question whose phone gave up is forgotten, whichever side holds it.

use super::Error;
use crate::control::{
    browser_live,
    changes::{Answer, Ask, AskId, Failure, Wanted},
    device_live, layout, voice,
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// Questions queued or being answered at once, from every phone.
const MAX_WAITING: usize = 16;
/// How long after Sheprd was last heard from it counts as open: longer than
/// its slowest poll, so a phone does not wait for a Sheprd that is gone.
const OPEN_FOR: Duration = Duration::from_secs(12);

#[derive(Default)]
pub(crate) struct Mailbox {
    arrived: Condvar,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    browser: VecDeque<browser_live::Ask>,
    simulator: VecDeque<device_live::Ask>,
    /// Layout changes queued for Sheprd.
    layout: VecDeque<layout::Ask>,
    voice: VecDeque<voice::Ask>,
    next: u64,
    queued: VecDeque<Ask>,
    /// Sheprd was last heard from then.
    seen: Option<Instant>,
    waiting: HashMap<AskId, Waiter>,
}

/// Where an answer goes: the phone waiting for it.
enum Waiter {
    Browser(oneshot::Sender<browser_live::Answer>),
    Simulator(oneshot::Sender<device_live::Answer>),
    Voice(oneshot::Sender<Option<voice::Answer>>),
    Changes(oneshot::Sender<Answer>),
    Layout(oneshot::Sender<layout::Answer>),
}

/// A question on its way. Dropped, it is withdrawn.
pub(crate) struct Pending<'a, T = Answer> {
    answer: oneshot::Receiver<T>,
    id: AskId,
    mailbox: &'a Mailbox,
}

impl<T> Pending<'_, T> {
    /// Withdraw only an intent the desktop has not taken. Once handed over,
    /// a lost answer cannot establish whether it was applied: never replay it.
    pub(crate) fn withdraw_layout(&self) -> bool {
        let mut inner = self.mailbox.inner();
        if !inner.layout.iter().any(|ask| ask.id == self.id) {
            return false;
        }
        inner.layout.retain(|ask| ask.id != self.id);
        inner.waiting.remove(&self.id);
        true
    }

    /// Sheprd's answer; `None` if the mailbox dropped the question.
    pub(crate) async fn answer(&mut self) -> Option<T> {
        (&mut self.answer).await.ok()
    }
}

impl<T> Drop for Pending<'_, T> {
    fn drop(&mut self) {
        let mut inner = self.mailbox.inner();
        inner.waiting.remove(&self.id);
        inner.browser.retain(|ask| ask.id != self.id);
        inner.simulator.retain(|ask| ask.id != self.id);
        inner.queued.retain(|ask| ask.id != self.id);
        inner.layout.retain(|ask| ask.id != self.id);
        inner.voice.retain(|ask| ask.id != self.id);
    }
}

impl Mailbox {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sheprd is open now.
    pub(crate) fn seen(&self) {
        self.seen_at(Instant::now());
    }

    /// Whether Sheprd is open: it was heard from lately.
    pub(crate) fn open(&self) -> bool {
        open_at(self.inner().seen, Instant::now())
    }

    fn seen_at(&self, now: Instant) {
        self.inner().seen = Some(now);
    }

    /// Queues a question about a workspace of the session `boot_id`.
    pub(crate) fn ask(
        &self,
        boot_id: String,
        workspace_id: String,
        wanted: Wanted,
        now: Instant,
    ) -> Result<Pending<'_>, Error> {
        let mut inner = self.inner();
        let id = inner.admit(now)?;
        let (sender, answer) = oneshot::channel();
        inner.waiting.insert(id, Waiter::Changes(sender));
        inner.queued.push_back(Ask {
            id,
            boot_id,
            workspace_id,
            wanted,
        });
        self.arrived.notify_all();
        Ok(Pending {
            answer,
            id,
            mailbox: self,
        })
    }

    /// Queues a change to the layout of Sheprd's Herdr 2 tab `tab`, at the
    /// pane of `terminal`.
    pub(crate) fn ask_layout(
        &self,
        tab: u64,
        terminal: String,
        op: layout::Op,
        now: Instant,
    ) -> Result<Pending<'_, layout::Answer>, Error> {
        let mut inner = self.inner();
        let id = inner.admit(now)?;
        let (sender, answer) = oneshot::channel();
        inner.waiting.insert(id, Waiter::Layout(sender));
        inner.layout.push_back(layout::Ask {
            id,
            tab,
            terminal,
            op,
        });
        self.arrived.notify_all();
        Ok(Pending {
            answer,
            id,
            mailbox: self,
        })
    }

    pub(crate) fn ask_browser(
        &self,
        mut ask: browser_live::Ask,
    ) -> Result<Pending<'_, browser_live::Answer>, Error> {
        let mut inner = self.inner();
        let id = inner.admit(Instant::now())?;
        if inner.browser.len() >= 4 || inner.browser.iter().any(|old| old.device == ask.device) {
            return Err(Error::Busy);
        }
        ask.id = id;
        let (sender, answer) = oneshot::channel();
        inner.waiting.insert(id, Waiter::Browser(sender));
        inner.browser.push_back(ask);
        self.arrived.notify_all();
        Ok(Pending {
            answer,
            id,
            mailbox: self,
        })
    }

    pub(crate) fn take_browser(&self, wait: Duration) -> Option<Box<browser_live::Ask>> {
        let (mut inner, _) = self
            .arrived
            .wait_timeout_while(self.inner(), wait, |inner| inner.browser.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        inner.browser.pop_front().map(Box::new)
    }

    pub(crate) fn answer_browser(&self, id: AskId, answer: browser_live::Answer) {
        let mut inner = self.inner();
        if matches!(inner.waiting.get(&id), Some(Waiter::Browser(_)))
            && let Some(Waiter::Browser(waiter)) = inner.waiting.remove(&id)
        {
            let _ = waiter.send(if answer.valid() {
                answer
            } else {
                browser_live::Answer::Unavailable
            });
        }
    }

    pub(crate) fn ask_simulator(
        &self,
        mut ask: device_live::Ask,
    ) -> Result<Pending<'_, device_live::Answer>, Error> {
        let mut inner = self.inner();
        let id = inner.admit(Instant::now())?;
        if inner.simulator.len() >= 4 || inner.simulator.iter().any(|old| old.device == ask.device)
        {
            return Err(Error::Busy);
        }
        ask.id = id;
        let (sender, answer) = oneshot::channel();
        inner.waiting.insert(id, Waiter::Simulator(sender));
        inner.simulator.push_back(ask);
        self.arrived.notify_all();
        Ok(Pending {
            answer,
            id,
            mailbox: self,
        })
    }

    pub(crate) fn take_simulator(&self, wait: Duration) -> Option<Box<device_live::Ask>> {
        let (mut inner, _) = self
            .arrived
            .wait_timeout_while(self.inner(), wait, |inner| inner.simulator.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        inner.simulator.pop_front().map(Box::new)
    }

    pub(crate) fn answer_simulator(&self, id: AskId, answer: device_live::Answer) {
        let mut inner = self.inner();
        if matches!(inner.waiting.get(&id), Some(Waiter::Simulator(_)))
            && let Some(Waiter::Simulator(waiter)) = inner.waiting.remove(&id)
        {
            let _ = waiter.send(if answer.valid() {
                answer
            } else {
                device_live::Answer::Unavailable
            });
        }
    }

    /// The GUI owns its keyring entry. The daemon holds an account only
    /// while the approved phone is exchanging it with the desktop.
    pub(crate) fn ask_voice(
        &self,
        offer: voice::Offer,
    ) -> Result<Pending<'_, Option<voice::Answer>>, Error> {
        let mut inner = self.inner();
        let id = inner.admit(Instant::now())?;
        let (sender, answer) = oneshot::channel();
        inner.waiting.insert(id, Waiter::Voice(sender));
        inner.voice.push_back(voice::Ask { id, offer });
        Ok(Pending {
            answer,
            id,
            mailbox: self,
        })
    }

    pub(crate) fn voice_count(&self) -> usize {
        self.inner().voice.len()
    }

    pub(crate) fn take_voice(&self) -> Vec<voice::Ask> {
        self.inner().voice.drain(..).collect()
    }

    pub(crate) fn answer_voice(&self, id: AskId, answer: Option<voice::Answer>) {
        let mut inner = self.inner();
        if matches!(inner.waiting.get(&id), Some(Waiter::Voice(_)))
            && let Some(Waiter::Voice(waiter)) = inner.waiting.remove(&id)
        {
            let _ = waiter.send(answer);
        }
    }

    /// Takes every queued question, waiting up to `wait` for one. Blocking:
    /// runs on the control connection's own thread.
    pub(crate) fn take(&self, wait: Duration) -> (Vec<Ask>, Vec<layout::Ask>) {
        self.seen();
        let (mut inner, _) = self
            .arrived
            .wait_timeout_while(self.inner(), wait, |inner| {
                inner.queued.is_empty() && inner.layout.is_empty()
            })
            .unwrap_or_else(PoisonError::into_inner);
        inner.seen = Some(Instant::now());
        let asks = inner.queued.drain(..).collect();
        (asks, inner.layout.drain(..).collect())
    }

    /// Hands Sheprd's answer to the phone waiting for it, if one still is.
    /// An answer past the bounds never reaches it.
    pub(crate) fn answer(&self, id: AskId, answer: Answer) {
        let answer = if answer.valid() {
            answer
        } else {
            tracing::warn!("Sheprd's answer about a workspace was out of bounds");
            Answer::Failed(Failure::Unreadable)
        };
        let mut inner = self.inner();
        if let Some(Waiter::Changes(_)) = inner.waiting.get(&id)
            && let Some(Waiter::Changes(waiting)) = inner.waiting.remove(&id)
        {
            let _ = waiting.send(answer);
        }
    }

    /// Hands Sheprd's answer about a layout change to its phone.
    pub(crate) fn answer_layout(&self, id: AskId, answer: layout::Answer) {
        let mut inner = self.inner();
        if let Some(Waiter::Layout(_)) = inner.waiting.get(&id)
            && let Some(Waiter::Layout(waiting)) = inner.waiting.remove(&id)
        {
            let _ = waiting.send(answer);
        }
    }
}

impl Inner {
    /// A new question's id, while Sheprd is open and the queue has room.
    fn admit(&mut self, now: Instant) -> Result<AskId, Error> {
        if !open_at(self.seen, now) {
            return Err(Error::NoDesktop);
        }
        if self.waiting.len() >= MAX_WAITING {
            return Err(Error::Busy);
        }
        let id = AskId(self.next);
        self.next += 1;
        Ok(id)
    }
}

fn open_at(seen: Option<Instant>, now: Instant) -> bool {
    seen.is_some_and(|seen| now.saturating_duration_since(seen) < OPEN_FOR)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
