//! Following a saved host's herdr-core to another route. The machine is the
//! same one, so its terminals, checkouts, and open tabs stay; only the link is
//! dialed anew, as after a dropped connection.

use super::{Host, Hub, hosts::Remote};
use crate::SheprdWindow;
use gpui::Context;
use sheprd_client::ConnectTarget;

impl Remote {
    /// Dials `target` from now on, keeping what the core last reported.
    fn reroute(&mut self, target: ConnectTarget) {
        self.hub.redial(Hub::remote(target.clone()));
        self.target = target;
    }
}

impl SheprdWindow {
    /// Points `host`'s core at the route its device uses now. Its views keep
    /// their last frame, dimmed, until the new link attaches each again.
    pub(crate) fn reroute_core_host(&mut self, host: &Host, cx: &mut Context<Self>) {
        let Host::Remote(scope) = host else {
            return;
        };
        let Some(target) = self.saved_target(scope).cloned() else {
            return;
        };
        let Some(remote) = self.core_terminals.remote.get_mut(scope) else {
            return;
        };
        if remote.target == target {
            return;
        }
        remote.reroute(target);
        self.stale_core_views(host, cx);
    }
}
