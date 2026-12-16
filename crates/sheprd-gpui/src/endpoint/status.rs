//! How an endpoint's state reads: the English word `herdr-gpui` commands
//! report, and the localized label the device picker shows.
use super::Endpoint;
use crate::{LiveState, i18n::fl};
use sheprd_client::VersionMismatch;

impl Endpoint {
    /// Whether its container is suspended, so nothing should dial it.
    pub(crate) fn suspended(&self) -> bool {
        #[cfg(feature = "container")]
        let suspended = crate::container::lifecycle::suspended(&self.connection.target);
        #[cfg(not(feature = "container"))]
        let suspended = false;
        suspended
    }

    /// The endpoint's state as `herdr-gpui` commands report it, in English.
    #[cfg(test)]
    pub fn status(&self) -> &'static str {
        self.status_with(
            &self.live,
            self.live.status.is_connected() && self.outage.is_none(),
        )
    }

    pub(crate) fn status_with(&self, live: &LiveState, online: bool) -> &'static str {
        match self.state_with(live, online) {
            "daemon-outdated" => "Herdr update needed", // i18n: data
            "client-outdated" => "app update needed",   // i18n: data
            state => state,
        }
    }

    /// The endpoint's state as the device picker shows it.
    #[cfg(test)]
    pub fn status_label(&self) -> String {
        self.status_label_with(
            &self.live,
            self.live.status.is_connected() && self.outage.is_none(),
        )
    }

    pub(crate) fn status_label_with(&self, live: &LiveState, online: bool) -> String {
        fl!("endpoint-status", state = self.state_with(live, online))
    }

    /// Which of `endpoint-status`'s cases the endpoint is in.
    fn state_with(&self, live: &LiveState, online: bool) -> &'static str {
        if !self.enabled {
            "disabled"
        } else if self.suspended() {
            "stopped"
        } else if online {
            "online"
        } else if self.detached {
            "detached"
        } else if let Some(mismatch) = &self.version_mismatch {
            // A refused handshake is an outage too, but says what fixes it.
            match mismatch {
                VersionMismatch::DaemonOutdated { .. } => "daemon-outdated",
                VersionMismatch::ClientOutdated { .. } => "client-outdated",
            }
        } else if self.outage.is_some() || live.error.is_some() {
            // Before `live`: a stopped handle can precede its disconnect state.
            "reconnecting"
        } else {
            "connecting"
        }
    }
}
