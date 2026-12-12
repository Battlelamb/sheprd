//! The secret requests of `sheprd modal secret` in `Home`: they are in no
//! transcript, so a phone learns here which chats wait for one.

use super::model::Home;
use crate::{control::vault::CommandRequest, hub::Layout};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Secret {
    pub(crate) id: String,
    /// The chat that asks.
    pub(crate) pane: String,
    pub(crate) key: String,
    pub(crate) dest: String,
    pub(crate) title: String,
}

impl Home {
    pub(super) fn list_secrets(&mut self, requests: &[CommandRequest], layout: &Layout) {
        let chats = || {
            layout
                .workspaces
                .iter()
                .filter(|workspace| !crate::hub::in_wsl(&workspace.id))
                .flat_map(|workspace| &workspace.chats)
        };
        self.secrets = requests
            .iter()
            .filter_map(|request| {
                let chat = chats().find(|chat| chat.endpoint == request.endpoint)?;
                Some(Secret {
                    id: request.id.clone(),
                    pane: chat.pane.clone(),
                    key: request.key.clone(),
                    dest: request.dest.clone(),
                    title: request.title.clone(),
                })
            })
            .collect();
    }
}
