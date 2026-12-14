//! Telling a chat that its secret was written, until it has heard: an agent
//! continues only once the receipt reaches it. A chat that is away gets it
//! when it is back. Should the daemon stop first, the request is listed
//! again, as its transcript shows no receipt, and can be answered again.

use super::requests::{Standing, standing};
use crate::{
    hub::Event,
    web::{Shared, State},
};
use sheprd_chat_protocol::{Command, CommandId, EntryKind, Origin, Transcript};
use std::time::Duration;
use tokio::sync::broadcast::{Receiver, error::RecvError};

/// How long until a receipt is tried again when no reconnection says sooner.
const RETRY: Duration = Duration::from_secs(15);

/// A receipt for the chat whose request was answered.
pub(crate) struct Note {
    /// For a request a command made, which its transcript does not show.
    pub(super) command: Option<CommandNote>,
    /// The request's id.
    pub(super) request: String,
    pub(super) pane: String,
    pub(super) text: String,
}

/// How a chat is known to have the receipt of a command's request: one
/// more message reads as it than when the secret was written.
pub(crate) struct CommandNote {
    pub(super) endpoint: String,
    before: usize,
    text: String,
}

impl CommandNote {
    pub(super) fn new(state: &State, pane: &str, text: &str) -> Option<Self> {
        let endpoint = state.hub.layout().chat(pane)?.1.endpoint.to_string();
        let before = state
            .hub
            .chat(pane)?
            .read(|transcript| Self::count(transcript, text));
        Some(Self {
            endpoint,
            before,
            text: text.to_owned(),
        })
    }

    pub(super) fn told(&self, transcript: &Transcript) -> bool {
        Self::count(transcript, &self.text) > self.before
    }

    fn count(transcript: &Transcript, receipt: &str) -> usize {
        let sent = transcript
            .entries
            .iter()
            .filter(|entry| matches!(&entry.kind, EntryKind::User { text, .. } if text == receipt));
        let queued = transcript
            .queued
            .iter()
            .filter(|queued| queued.text == receipt);
        sent.count() + queued.count()
    }
}

/// Sends `note` as a prompt from `origin`, again after each failure, until
/// its chat shows it or is gone.
pub(crate) async fn tell(state: Shared, origin: Origin, note: Note) {
    // From before the first try, so no reconnection goes unseen.
    let mut events = state.hub.subscribe_all();
    loop {
        // A try that failed may have arrived all the same, which the
        // transcript shows only once the chat's missed changes are in.
        let standing = if caught_up(&state, &note.pane).await {
            standing(&state, &note)
        } else {
            standing(&state, &note).unless_open()
        };
        match standing {
            Standing::Answered | Standing::Gone => return,
            Standing::Away => {}
            Standing::Open => {
                let prompt = Command::Prompt {
                    text: note.text.clone(),
                    attachments: Vec::new(),
                    origin: Some(origin.clone()),
                };
                match state.hub.command(&note.pane, prompt).await {
                    Ok(None) => return,
                    Ok(Some(rejection)) => {
                        tracing::warn!(%rejection, "a chat refused its secret's receipt");
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not tell a chat its secret was written");
                    }
                }
            }
        }
        let _ = tokio::time::timeout(RETRY, reconnected(&mut events, &note.pane)).await;
    }
}

/// Whether everything the chat in `pane` did before now is in its
/// transcript here. A chat answers on the connection its changes come on,
/// in order, so once it answers a command they have all arrived; the command
/// withdraws a prompt that never was, which changes nothing.
async fn caught_up(state: &Shared, pane: &str) -> bool {
    let nothing = Command::Unqueue {
        id: CommandId::random(),
    };
    state.hub.command(pane, nothing).await.is_ok()
}

/// Waits until `pane`'s chat connects or drops, or may have.
async fn reconnected(events: &mut Receiver<(String, Event)>, pane: &str) {
    loop {
        match events.recv().await {
            Ok((from, Event::Connection | Event::Reset { .. })) if from == pane => return,
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => return,
            // The hub is going away; the timeout paces what is left.
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}
