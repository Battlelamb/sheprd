//! Secrets that `sheprd modal secret` asks for in a chat, offered to paired
//! phones through the remote control daemon while their card is open. The
//! card and the phones race fairly: the daemon says who was first, and
//! tells the chat itself when a phone was.

use super::{ActiveInteraction, InteractionStore, Payload, vault};
use crate::{
    SheprdWindow,
    remote::supervisor::{Supervisor, Take},
};
use gpui::{Context, Entity};
use sheprd_chat_protocol::EndpointId;
use sheprd_remote_control::control::vault::CommandRequest;

/// What a click on the card's button answers.
#[derive(Clone)]
pub(super) struct SecretAnswer {
    pub(super) item_id: String,
    pub(super) key: String,
    pub(super) dest: String,
    pub(super) pane: Option<String>,
    pub(super) workspace_root: Option<std::path::PathBuf>,
}

/// How phones stand toward a `sheprd modal secret` card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Offered {
    /// Phones may answer it.
    Open(CommandRequest),
    /// It is being answered here; phones may not, nor a second click.
    Taking(CommandRequest),
    /// A phone answered it, so it takes no other answer.
    Answered,
}

/// What a click on the card may do.
#[derive(Debug, Eq, PartialEq)]
enum Withdrawn {
    /// Write: no phone was offered it.
    Local,
    /// Write once the daemon has taken it from phones.
    Take(CommandRequest),
    /// Nothing: it is being answered, or a phone answered it.
    Busy,
}

impl ActiveInteraction {
    /// Whether the card takes an answer here now: not while one is being
    /// written, nor once a phone gave one.
    pub(super) fn takes_secret(&self) -> bool {
        !matches!(self.offered, Some(Offered::Taking(_) | Offered::Answered))
    }
}

impl InteractionStore {
    /// Lets phones answer the secret card `id`, asked by the chat at
    /// `endpoint`.
    pub(crate) fn offer_secret(&mut self, id: &str, endpoint: EndpointId) {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return;
        };
        if let Payload::Secret { key, dest, .. } = &item.parsed.payload {
            item.offered = Some(Offered::Open(CommandRequest {
                id: new_id(),
                endpoint,
                key: key.clone(),
                dest: dest.clone(),
                title: item.parsed.title.clone(),
                reason: item.parsed.body.clone(),
            }));
        }
    }

    /// The requests phones may answer now.
    pub(crate) fn offered_secrets(&self) -> Vec<CommandRequest> {
        self.items
            .iter()
            .filter_map(|item| match &item.offered {
                Some(Offered::Open(request)) => Some(request.clone()),
                _ => None,
            })
            .collect()
    }

    /// A phone answered `request`, whose receipt is `summary`. Whether a
    /// card was still open for it.
    pub(crate) fn answered_by_phone(&mut self, request: &str, summary: String) -> bool {
        let item = self.items.iter_mut().find(|item| {
            matches!(
                &item.offered,
                Some(Offered::Open(offered) | Offered::Taking(offered)) if offered.id == request
            )
        });
        let Some(item) = item else {
            return false;
        };
        item.offered = Some(Offered::Answered);
        item.feedback = Some(summary);
        true
    }

    /// Stops offering the card `id`, which is being answered here.
    fn withdraw(&mut self, id: &str) -> Withdrawn {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return Withdrawn::Busy;
        };
        match item.offered.take() {
            None => Withdrawn::Local,
            Some(Offered::Open(request)) => {
                item.offered = Some(Offered::Taking(request.clone()));
                Withdrawn::Take(request)
            }
            closed @ Some(Offered::Taking(_) | Offered::Answered) => {
                item.offered = closed;
                Withdrawn::Busy
            }
        }
    }

    /// Settles the card `id`, which the desktop was answering, in `state`:
    /// `None` leaves it to the desktop alone. A phone's answer heard
    /// meanwhile stands.
    fn settle(&mut self, id: &str, state: Option<Offered>) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id)
            && matches!(item.offered, Some(Offered::Taking(_)))
        {
            item.offered = state;
        }
    }
}

/// A request id phones have never seen: the daemon keeps every taken one
/// closed, so a card offered again after a failed write needs a new one.
fn new_id() -> String {
    format!("cmd-{}", uuid::Uuid::new_v4().simple())
}

impl SheprdWindow {
    /// Writes `raw` where the card asks, unless a phone already answered.
    pub(super) fn answer_secret(
        &mut self,
        store: Entity<InteractionStore>,
        answer: SecretAnswer,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let SecretAnswer {
            item_id,
            key,
            dest,
            pane,
            workspace_root,
        } = answer;
        let root = workspace_root.or_else(|| {
            pane.as_deref()
                .and_then(|pane| self.workspace_path_for_pane(pane))
        });
        let withdrawn = store.update(cx, |s, cx| {
            let withdrawn = s.withdraw(&item_id);
            if withdrawn != Withdrawn::Busy {
                s.set_feedback(&item_id, format!("Writing {key}…"));
                cx.notify();
            }
            withdrawn
        });
        let (offered, taken) = match withdrawn {
            Withdrawn::Busy => return,
            Withdrawn::Local => (None, None),
            Withdrawn::Take(request) => {
                let taken = Supervisor::take_secret(cx, &request.id);
                (Some(request), Some(taken))
            }
        };
        cx.spawn(async move |this, cx| {
            let taken = match taken {
                Some(taken) => taken.await,
                None => Take::Ours,
            };
            let stop = match taken {
                Take::Ours => None,
                Take::Phone(summary) => Some((summary, Some(Offered::Answered))),
                // A phone may have written: write nothing, and let the next
                // click ask again under the same id.
                Take::Unknown(error) => Some((
                    match error {
                        Some(error) => {
                            format!("Could not check with paired phones ({error}). Try again.")
                        }
                        None => "Could not check with paired phones. Try again.".to_owned(),
                    },
                    offered.clone().map(Offered::Open),
                )),
            };
            if let Some((feedback, state)) = stop {
                cx.update(|cx| {
                    store.update(cx, |s, cx| {
                        s.settle(&item_id, state);
                        s.set_feedback(&item_id, feedback);
                        cx.notify();
                    });
                });
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    let secret = vault::SecretValue::new(raw)?;
                    let destination = vault::parse_destination(&dest)?;
                    vault::inject(root.as_deref(), &key, &destination, &secret)
                })
                .await;
            cx.update(|cx| {
                let (feedback, again) = match result {
                    Ok(receipt) => {
                        if let Some(pane) = pane.as_deref() {
                            let _ = this.update(cx, |window, cx| {
                                window.send_interaction_reply(pane, &receipt.summary, cx);
                            });
                        }
                        (receipt.summary, None)
                    }
                    // Phones may answer it again, under an id not taken.
                    Err(error) => (
                        error.to_string(),
                        offered.map(|request| {
                            Offered::Open(CommandRequest {
                                id: new_id(),
                                ..request
                            })
                        }),
                    ),
                };
                store.update(cx, |s, cx| {
                    s.set_feedback(&item_id, feedback);
                    s.settle(&item_id, again);
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
