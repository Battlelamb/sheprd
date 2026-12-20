//! Single-connection background sync across hosts.
//!
//! When a remote SSH host already has an active multiplexer (`sheprd-acp
//! multiplex`), switching to another host keeps that background host's native
//! ACP chat streams attached over its single mux channel at
//! [`Priority::Background`], bounded by [`sheprd_chat_protocol::mux::MAX_STREAMS`].
//! Returning to that host promotes its on-screen panes to [`Priority::High`]
//! immediately with an already-synced transcript.

use super::{
    Route, Surface, Target,
    chats::{ChatPane, Chats},
    discovery,
};
use crate::SheprdWindow;
use sheprd_client::{ConnectTarget, protocol::ClientShellSnapshot};
use std::collections::HashSet;

/// Appends native ACP chat targets from background SSH hosts whose single
/// multiplexer connection is already active.
///
/// Targets are deduplicated by `(route, pane_id)` so a background host's chat
/// can stay synced even when the selected host has a pane with the same id;
/// `Chats::set_selected_route` isolates foreground rendering and focus lookups
/// to the selected route. Only native ACP endpoints (`existing: None`) are
/// included; observed CLI agents never open background direct SSH channels.
pub(super) fn collect_background_targets<'a>(
    mut known: Vec<Target>,
    hosts: impl IntoIterator<Item = (&'a ConnectTarget, &'a crate::state::LiveState)>,
    multiplexed: impl Fn(&Route) -> bool,
) -> Vec<Target> {
    let mut seen: HashSet<(Route, String)> = known
        .iter()
        .map(|target| (target.route.clone(), target.pane_id.clone()))
        .collect();
    for (connect_target, live) in hosts {
        let Some(route @ Route::Ssh(_)) = discovery::route(connect_target, live) else {
            continue;
        };
        if !multiplexed(&route) {
            continue;
        }
        let Some(snapshot) = live.latest_snapshot() else {
            continue;
        };
        extend_snapshot_targets(&mut known, &mut seen, snapshot, &route);
    }
    known
}

fn extend_snapshot_targets(
    known: &mut Vec<Target>,
    seen: &mut HashSet<(Route, String)>,
    snapshot: &ClientShellSnapshot,
    route: &Route,
) {
    for target in discovery::targets(snapshot, Some(route)) {
        if target.existing.is_none() && seen.insert((target.route.clone(), target.pane_id.clone()))
        {
            known.push(target);
        }
    }
}

/// Whether `target` is currently shown on screen in this window.
///
/// A background host's `Surface::Herdr` pane is never shown on screen even if
/// its pane id coincides with a pane on the selected endpoint.
pub(super) fn is_shown_target(
    target: &Target,
    selected_route: Option<&Route>,
    on_screen: &[String],
    painted: &[String],
) -> bool {
    if target.surface == Surface::Herdr && selected_route != Some(&target.route) {
        return false;
    }
    on_screen
        .iter()
        .chain(painted)
        .any(|pane| pane == &target.pane_id)
}

impl Chats {
    /// The chat attached at exactly `target`, on the selected host or not.
    pub(crate) fn at(&self, target: &Target) -> Option<&ChatPane> {
        self.all_panes().find(|pane| pane.target == *target)
    }

    pub(in crate::chat) fn at_mut(&mut self, target: &Target) -> Option<&mut ChatPane> {
        self.all_panes_mut().find(|pane| pane.target == *target)
    }
}

impl SheprdWindow {
    /// The chat this window holds over the Herdr 1 pane `pane` of the host at
    /// `index`. Pane ids repeat across hosts, and across two sessions of one
    /// host, so a chat must be the one its host's snapshot names.
    pub(crate) fn host_chat(&self, index: usize, pane: &str) -> Option<&ChatPane> {
        if index == self.selected_endpoint {
            let snapshot = self.live.snapshot.as_deref()?;
            return self.chats.pane(pane).filter(|chat| {
                let target = &chat.target;
                target.surface == Surface::Herdr
                    && (target.existing.is_some()
                        || discovery::targets(snapshot, Some(&target.route)).contains(target))
            });
        }
        let endpoint = self.endpoints.get(index).filter(|host| host.enabled)?;
        let route = discovery::route(&endpoint.connection.target, &endpoint.live)?;
        discovery::targets(endpoint.live.latest_snapshot()?, Some(&route))
            .into_iter()
            .filter(|target| target.pane_id == pane)
            .find_map(|target| self.chats.at(&target))
    }

    /// Extends `known` with native ACP chats from connected background SSH
    /// hosts whose multiplexer is already up.
    pub(super) fn with_background_host_chats(
        &self,
        known: Vec<Target>,
        enabled: bool,
    ) -> Vec<Target> {
        if !enabled {
            return known;
        }
        let background = self
            .endpoints
            .iter()
            .enumerate()
            .filter(|(index, endpoint)| *index != self.selected_endpoint && endpoint.enabled)
            .map(|(_, endpoint)| (&endpoint.connection.target, &endpoint.live));
        collect_background_targets(known, background, Route::multiplexed)
    }
}
