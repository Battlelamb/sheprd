//! Following a host's chats to another route. A chat is found by how it is
//! reached as well as by its program, so one left on the old route would read
//! as a chat that ended and show its terminal while a new one loads.

use super::{ChatPane, Chats};
use crate::{
    chat::{Error, Route, Surface, Target},
    core_terminals::Host,
    i18n::fl,
};
use sheprd_chat_protocol::MAX_ATTACHMENTS;
use std::path::PathBuf;

impl Target {
    /// Whether `other` is this same chat, perhaps reached over another route
    /// since: its endpoint ID is random, and no two programs share one.
    pub(crate) fn same_chat(&self, other: &Self) -> bool {
        self.endpoint == other.endpoint
            && self.existing == other.existing
            && self.pane_id == other.pane_id
            && self.surface == other.surface
            && (self.route == other.route
                || matches!((&self.route, &other.route), (Route::Ssh(_), Route::Ssh(_))))
    }
}

impl Chats {
    /// Moves every chat of `host` reached over `from` to `to`, transcript,
    /// composer, and unsent files included; each connects anew from where it
    /// was. `shared` says another saved session still uses `from`, so the
    /// Herdr 1 chats on it, which do not name their host, stay.
    pub(crate) fn reroute(&mut self, from: &Route, to: &Route, host: &Host, shared: bool) {
        let moves = |target: &Target| {
            target.route == *from
                && target.existing.is_none()
                && match &target.surface {
                    Surface::RemoteCore { host: on, .. } => on == host,
                    Surface::Herdr => !shared,
                    Surface::Core(_) => false,
                }
        };
        let rerouted = |target: &Target| Target {
            route: to.clone(),
            ..target.clone()
        };
        for pane in &mut self.panes {
            if moves(&pane.target) {
                pane.target = rerouted(&pane.target);
                pane.redial();
            }
        }
        self.resting.reroute(moves, rerouted);
        self.raw = std::mem::take(&mut self.raw)
            .into_iter()
            .map(|target| {
                if moves(&target) {
                    rerouted(&target)
                } else {
                    target
                }
            })
            .collect();
        self.parked = std::mem::take(&mut self.parked)
            .into_iter()
            .map(|(target, files)| {
                let target = if moves(&target) {
                    rerouted(&target)
                } else {
                    target
                };
                (target, files)
            })
            .collect();
    }

    /// The chat `target` names, attached or resting, on whichever route it is
    /// reached now. Work started for it, such as copying files, finishes
    /// there, or the chat would wait on it for good.
    pub(in crate::chat) fn chat_mut(&mut self, target: &Target) -> Option<&mut ChatPane> {
        match self
            .panes
            .iter()
            .position(|pane| pane.target.same_chat(target))
        {
            Some(index) => self.panes.get_mut(index),
            None => self.resting.get_mut(target),
        }
    }

    /// The Herdr 1 chats reached over `route`, attached or resting. Their
    /// daemon lists none of them while its link is down.
    pub(in crate::chat) fn herdr_chats_on(&self, route: &Route) -> Vec<Target> {
        self.panes
            .iter()
            .chain(self.resting.panes())
            .map(|pane| &pane.target)
            .filter(|target| {
                target.route == *route
                    && target.surface == Surface::Herdr
                    && target.existing.is_none()
            })
            .cloned()
            .collect()
    }
}

impl ChatPane {
    /// Adds `paths` to the next prompt, skipping ones already there and any
    /// past [`MAX_ATTACHMENTS`].
    pub(in crate::chat) fn take_files(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if self.attachments.len() >= MAX_ATTACHMENTS {
                self.error = Some(fl!("chat-files-too-many", count = MAX_ATTACHMENTS));
                break;
            }
            if !self.attachments.contains(&path) {
                self.attachments.push(path);
            }
        }
    }

    /// Lets the connection go and dials again at the next poll, showing the
    /// transcript meanwhile. Unlike a failed connection, nothing is wrong
    /// with the chat, so it neither backs off nor says so.
    fn redial(&mut self) {
        self.link = None;
        self.live_since = None;
        self.retry_at = None;
        self.failures = 0;
        self.permanent = false;
        self.dialed = None;
        self.syncing = true;
        self.session.lost(&Error::Closed);
    }
}
