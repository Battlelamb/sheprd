//! A phone's finder or quick question: a temporary chat that looks for what
//! its search did not find, or answers what it was asked, in a workspace of its own outside any project. The chat ends by
//! itself once idle (`sheprd-acp --find-file`); its workspace goes with it.

use crate::{
    hub::Layout,
    web::{ApiError, Shared, workspace},
};
use serde::Deserialize;
use sheprd_chat_protocol::find::{Find, MAX_PLACES};
use std::{io::Write as _, time::Duration};

/// How often a finder's workspace is looked at.
const CHECK: Duration = Duration::from_secs(30);
/// How many looks in a row must agree, as a chat leaves the list for a
/// moment while its link or Herdr reconnects.
const AGREE: u32 = 4;

/// What the phone's search already knew.
#[derive(Debug, Deserialize)]
pub(super) struct Request {
    /// One line for each space and chat the phone lists, on any computer.
    #[serde(default)]
    places: String,
    /// A quick question, not a search that found nothing.
    #[serde(default)]
    ask: bool,
}

impl Request {
    pub(super) fn check(&self) -> Result<(), ApiError> {
        if self.places.len() > MAX_PLACES {
            return Err(ApiError::Invalid("the search is too long"));
        }
        Ok(())
    }

    /// Writes the private file the chat's program reads and removes; gone
    /// when the answer is dropped, if the program never did. The phone's
    /// prompt follows once its mode and model are set, and still says what
    /// to find if this cannot be written.
    pub(super) async fn write(self) -> Option<tempfile::TempPath> {
        let find = Find {
            prompt: String::new(),
            places: self.places,
            ask: self.ask,
        };
        let written = tokio::task::spawn_blocking(move || {
            let mut file = tempfile::Builder::new()
                .prefix("sheprd-find-")
                .suffix(".json")
                .tempfile()?;
            serde_json::to_writer(&mut file, &find)?;
            file.flush()?;
            Ok::<_, std::io::Error>(file.into_temp_path())
        })
        .await
        .ok()?;
        written
            .inspect_err(|error| {
                tracing::warn!(%error, "A search's chat looks without what the phone knew");
            })
            .ok()
    }
}

/// Closes `created` once the chat in `pane` ended, unless the person put
/// something else there. A daemon restarted meanwhile leaves it open.
pub(super) fn close_when_done(state: &Shared, created: String, pane: String) {
    let state = state.clone();
    tokio::spawn(async move {
        let mut finder = Finder::new(created, pane);
        loop {
            tokio::time::sleep(CHECK).await;
            let next = finder.look(&state.hub.layout());
            match next {
                Next::Wait => {}
                Next::Leave => return,
                Next::Close(workspace) => {
                    if let Err(error) = workspace::close_for_daemon(&state, workspace).await {
                        tracing::warn!(%error, "A finished search's workspace stays open");
                    }
                    return;
                }
            }
        }
    });
}

#[derive(Debug, Eq, PartialEq)]
enum Next {
    Wait,
    Leave,
    Close(String),
}

/// A finder's workspace as the last looks saw it.
#[derive(Debug)]
struct Finder {
    /// Its id, which changes once Sheprd keeps the workspace.
    workspace: String,
    pane: String,
    ended: u32,
}

impl Finder {
    fn new(workspace: String, pane: String) -> Self {
        Self {
            workspace,
            pane,
            ended: 0,
        }
    }

    fn look(&mut self, layout: &Layout) -> Next {
        if let Some((workspace, _)) = layout.chat(&self.pane) {
            self.workspace.clone_from(&workspace.id);
            self.ended = 0;
            return Next::Wait;
        }
        self.ended += 1;
        if self.ended < AGREE {
            return Next::Wait;
        }
        let Some(workspace) = layout.workspace(&self.workspace) else {
            return Next::Leave;
        };
        // What is left of the chat is at most the shell it ran in.
        let alone = workspace.chats.is_empty()
            && workspace
                .terminals
                .iter()
                .flat_map(|terminal| &terminal.panes)
                .all(|pane| pane.pane == self.pane);
        if alone {
            Next::Close(self.workspace.clone())
        } else {
            Next::Leave
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
