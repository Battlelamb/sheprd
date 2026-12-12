//! Offers open `sheprd modal secret` cards to paired phones, and closes the
//! ones a phone answers. The daemon forgets an offer that is not renewed,
//! so while any card is open it is sent every second, which is also how an
//! answer is heard of.

use super::*;
use crate::agent_interactions::InteractionStore;
use sheprd_remote_control::control::vault::{Answered, CommandRequest, Offer};

const RENEW: Duration = Duration::from_secs(1);
/// After a failure, as an older daemon refuses each offer.
const RETRY: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Secrets {
    sending: bool,
    /// What the daemon last took.
    sent: Vec<CommandRequest>,
    /// When the next offer is due though nothing changed.
    pub(super) due: Option<Instant>,
    failed: bool,
    /// Whether the daemon takes offers, so phones may have seen a card. An
    /// older one, or none, does not: the desktop answers alone.
    pub(super) supported: bool,
}

impl Supervisor {
    pub(super) fn poll_secrets(cx: &mut App) {
        let requests = InteractionStore::try_global(cx)
            .map(|store| store.read(cx).offered_secrets())
            .unwrap_or_default();
        let supervisor = cx.global_mut::<Self>();
        let secrets = &supervisor.secrets;
        let changed = requests != secrets.sent;
        let waiting = secrets.due.is_some_and(|due| Instant::now() < due);
        if secrets.sending
            || !matches!(supervisor.health, Health::Running(_))
            || (!changed && requests.is_empty())
            || (waiting && (secrets.failed || !changed))
        {
            return;
        }
        let Some(client) = Self::client(cx) else {
            return;
        };
        cx.global_mut::<Self>().secrets.sending = true;
        let answer = client.request(Request::SecretRequests(Offer {
            requests: requests.clone(),
            taking: None,
        }));
        cx.spawn(async move |cx| {
            let answer = answer.await;
            cx.update(|cx| {
                let secrets = &mut cx.global_mut::<Self>().secrets;
                secrets.sending = false;
                let answered = match answer {
                    Ok(Response::SecretRequests { answered }) => answered,
                    failed => {
                        if failed.as_ref().is_err_and(refuses_offers) {
                            secrets.supported = false;
                        }
                        secrets.failed = true;
                        secrets.sent.clear();
                        secrets.due = Some(Instant::now() + RETRY);
                        return;
                    }
                };
                secrets.failed = false;
                secrets.supported = true;
                secrets.sent = requests;
                secrets.due = Some(Instant::now() + RENEW);
                Self::close_answered(cx, answered);
            });
        })
        .detach();
    }

    fn close_answered(cx: &mut App, answered: Vec<Answered>) {
        let Some(store) = InteractionStore::try_global(cx).filter(|_| !answered.is_empty()) else {
            return;
        };
        store.update(cx, |store, cx| {
            for Answered { id, summary } in answered {
                store.answered_by_phone(&id, summary);
            }
            cx.notify();
        });
        cx.refresh_windows();
    }

    /// Keeps phones from answering `request`, which is being answered here,
    /// and says who answers it. Without a daemon no phone can.
    pub(crate) fn take_secret(cx: &App, request: &str) -> Task<Take> {
        let on = cx
            .try_global::<Self>()
            .is_some_and(|supervisor| !matches!(supervisor.health, Health::Off));
        let Some(client) = Self::client(cx).filter(|_| on) else {
            return Task::ready(Take::Ours);
        };
        let requests = InteractionStore::try_global(cx)
            .map(|store| store.read(cx).offered_secrets())
            .unwrap_or_default();
        let id = request.to_owned();
        let answer = client.request(Request::SecretRequests(Offer {
            requests,
            taking: Some(id.clone()),
        }));
        cx.spawn(async move |cx| {
            let answer = answer.await;
            let supported = cx.update(|cx| {
                cx.try_global::<Self>()
                    .is_some_and(|supervisor| supervisor.secrets.supported)
            });
            Take::from_answer(answer, &id, supported)
        })
    }
}

/// Who answers a request the desktop means to.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Take {
    /// The desktop: no phone can any more.
    Ours,
    /// A phone was first; its receipt.
    Phone(String),
    /// The daemon could not say, so a phone may have answered: nothing is
    /// written until a later take does. Its error, unless it answered
    /// something else.
    Unknown(Option<String>),
}

impl Take {
    /// What `answer` to a take of `id` means, from a daemon that has taken
    /// an offer (`supported`) or not.
    fn from_answer(answer: Result<Response, control::Error>, id: &str, supported: bool) -> Self {
        match answer {
            Ok(Response::SecretRequests { answered }) => answered
                .into_iter()
                .find(|one| one.id == id)
                .map_or(Self::Ours, |one| Self::Phone(one.summary)),
            // No daemon listens, so none offered it to phones.
            Err(control::Error::Connect(_)) => Self::Ours,
            // A daemon that never took an offer never showed it to phones.
            Err(error) if !supported && refuses_offers(&error) => Self::Ours,
            Err(error) => Self::Unknown(Some(error.to_string())),
            Ok(_) => Self::Unknown(None),
        }
    }
}

/// Whether `error` is how a daemon older than offers answers one: it
/// refuses the request, or closes the connection on a request it cannot
/// read.
fn refuses_offers(error: &control::Error) -> bool {
    matches!(
        error,
        control::Error::Connect(_)
            | control::Error::NoAnswer
            | control::Error::Daemon {
                code: control::ErrorCode::Unsupported,
                ..
            }
    )
}
