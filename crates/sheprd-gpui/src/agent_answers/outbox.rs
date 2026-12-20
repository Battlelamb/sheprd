//! Answers on their way to their chats: held for a moment first, so that a
//! slip can be taken back, then sent.
//!
//! Nothing can be recalled from an agent, so the wait comes before sending.
//! While it lasts the chat is read again and again: once it asks something
//! else, or was answered some other way, the answer is dropped. The window
//! holding the chat sends it, whatever becomes of the panel or page it was
//! given in. When that window closes or the app quits first, nothing is sent
//! and the agent goes on waiting.
// i18n: migrated

use super::Request;
use crate::{
    SheprdWindow, chat,
    i18n::{Localize, fl},
    window::Flash,
};
use gpui::{App, Context, Global};
use std::time::{Duration, Instant};

/// How long a sent answer may go without its chat moving on before its
/// choices come back.
const UNTAKEN: Duration = Duration::from_secs(5);
/// How often a held answer's chat is checked.
const CHECK: Duration = Duration::from_millis(100);

#[derive(Debug)]
enum Stage {
    Held,
    Sent(Instant),
    /// Held, then not sent, and why.
    Dropped(Instant, String),
}

#[derive(Debug)]
struct Entry {
    id: u64,
    request: Request,
    index: usize,
    stage: Stage,
}

impl Entry {
    fn over(&self, now: Instant) -> bool {
        match &self.stage {
            Stage::Held => false,
            Stage::Sent(at) | Stage::Dropped(at, _) => {
                now.saturating_duration_since(*at) >= UNTAKEN
            }
        }
    }
}

/// The answer given to a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Given {
    pub label: String,
    pub index: usize,
    /// It has not gone out yet, and can be taken back.
    pub held: bool,
}

/// The answers on their way, whichever window or panel they were given in,
/// so no other one offers the same request again meanwhile.
#[derive(Debug, Default)]
pub(crate) struct Outbox {
    entries: Vec<Entry>,
    last: u64,
}

impl Global for Outbox {}

impl Outbox {
    fn entry<'a>(request: &Request, cx: &'a App) -> Option<&'a Entry> {
        let now = Instant::now();
        cx.try_global::<Self>()?
            .entries
            .iter()
            .find(|entry| !entry.over(now) && entry.request.same(request))
    }

    /// The answer held for `request`, or sent and not taken yet.
    pub(crate) fn given(request: &Request, cx: &App) -> Option<Given> {
        let entry = Self::entry(request, cx)?;
        let held = match entry.stage {
            Stage::Held => true,
            Stage::Sent(_) => false,
            Stage::Dropped(..) => return None,
        };
        Some(Given {
            label: entry.request.answers.get(entry.index)?.label.clone(),
            index: entry.index,
            held,
        })
    }

    /// Why the answer held for `request` was not sent in the end.
    pub(crate) fn dropped(request: &Request, cx: &App) -> Option<String> {
        match &Self::entry(request, cx)?.stage {
            Stage::Dropped(_, why) => Some(why.clone()),
            _ => None,
        }
    }

    /// Takes back the answer held for `request`, or else the last one held.
    /// The request it was for, unless none is held any more.
    pub(crate) fn undo(request: Option<&Request>, cx: &mut App) -> Option<Request> {
        let entries = &mut cx.default_global::<Self>().entries;
        let held = |entry: &Entry| matches!(entry.stage, Stage::Held);
        let at = match request {
            Some(request) => entries
                .iter()
                .position(|entry| held(entry) && entry.request.same(request)),
            None => entries.iter().rposition(held),
        }?;
        Some(entries.remove(at).request)
    }

    /// Notes answer `index` of `request`, in place of any before it.
    fn note(request: &Request, index: usize, stage: Stage, cx: &mut App) -> u64 {
        let now = Instant::now();
        let outbox = cx.default_global::<Self>();
        outbox
            .entries
            .retain(|entry| !entry.over(now) && !entry.request.same(request));
        outbox.last += 1;
        outbox.entries.push(Entry {
            id: outbox.last,
            request: request.clone(),
            index,
            stage,
        });
        outbox.last
    }

    pub(super) fn sent(request: &Request, index: usize, cx: &mut App) {
        Self::note(request, index, Stage::Sent(Instant::now()), cx);
    }

    /// As if answer `index` of a made-up `request` was just given.
    #[cfg(feature = "integration-test")]
    pub(crate) fn sample(request: &Request, index: usize, cx: &mut App) {
        Self::note(request, index, Stage::Held, cx);
    }

    fn held(id: u64, cx: &App) -> Option<(Request, usize)> {
        cx.try_global::<Self>()?
            .entries
            .iter()
            .find(|entry| entry.id == id && matches!(entry.stage, Stage::Held))
            .map(|entry| (entry.request.clone(), entry.index))
    }

    fn forget(id: u64, cx: &mut App) {
        cx.default_global::<Self>()
            .entries
            .retain(|entry| entry.id != id);
    }
}

impl SheprdWindow {
    /// Whether the chat of `request` still asks exactly that, and no answer
    /// to it is already on its way, such as one given in the chat itself.
    fn still_asks(&self, request: &Request) -> bool {
        self.chats.at(&request.target).is_some_and(|pane| {
            !pane.session.answering(request.permission)
                && Request::of(pane).as_ref() == Some(request)
        })
    }

    /// Answers `request` with its answer `index` once the configured moment
    /// to take it back has passed. False when its chat no longer asks that,
    /// and nothing will be sent.
    pub(crate) fn give_answer(
        &mut self,
        request: &Request,
        index: usize,
        cx: &mut Context<Self>,
    ) -> chat::Result<bool> {
        let delay = self.config.inbox.undo();
        if delay.is_zero() {
            return self.answer_request(request, index, cx);
        }
        if index >= request.answers.len() || !self.still_asks(request) {
            return Ok(false);
        }
        let id = Outbox::note(request, index, Stage::Held, cx);
        cx.spawn(async move |this, cx| {
            let mut left = delay;
            loop {
                let step = left.min(CHECK);
                cx.background_executor().timer(step).await;
                left = left.saturating_sub(step);
                match this.update(cx, |view, cx| view.tend_held(id, left.is_zero(), cx)) {
                    Ok(true) => {}
                    Ok(false) => return,
                    // Its window closed, and the chat with it.
                    Err(_) => {
                        cx.update(|cx| Outbox::forget(id, cx));
                        return;
                    }
                }
            }
        })
        .detach();
        cx.notify();
        Ok(true)
    }

    /// Looks after held answer `id`, sending it once `due`. Whether it is
    /// still held.
    fn tend_held(&mut self, id: u64, due: bool, cx: &mut Context<Self>) -> bool {
        let Some((request, index)) = Outbox::held(id, cx) else {
            return false;
        };
        let asks = self.still_asks(&request);
        if asks && !due {
            return true;
        }
        let sent = if asks {
            self.answer_request(&request, index, cx)
        } else {
            Ok(false)
        };
        let why = match sent {
            Ok(true) => None,
            Ok(false) => Some(fl!("inbox-moved-on")),
            Err(error) => Some(error.localize()),
        };
        if let Some(why) = why {
            let stage = Stage::Dropped(Instant::now(), why.clone());
            Outbox::note(&request, index, stage, cx);
            self.show_flash(Flash::warning(why), cx);
        }
        cx.notify();
        false
    }
}
