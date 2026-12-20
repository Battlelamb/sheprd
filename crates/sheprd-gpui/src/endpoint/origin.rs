//! Where a device runs and how it is reached, for the mark before its name in
//! the sidebar. Read from the connection target alone: upstream's host catalog
//! keeps no record of how a host was added, so an SSH host is recognized by
//! the names Coder's and Tailscale's own setups give it.

use crate::{endpoint::Endpoint, i18n::fl};
use sheprd_client::{ConnectTarget, RouteKind};
use std::net::IpAddr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// This machine's own daemon.
    Local,
    Ssh,
    /// An SSH host on the same local network.
    Lan,
    /// An SSH host on the user's tailnet.
    Tailscale,
    /// An SSH host reached through a Sheprd relay (`*.sheprd.invalid`).
    Relay,
    /// A WSL distribution on this Windows machine.
    Wsl,
    /// A machine a cloud provider created. `ssh` is a host the provider's CLI
    /// wrote into `~/.ssh/config` rather than one saved as a cloud device.
    #[cfg(feature = "cloud")]
    Cloud {
        provider: crate::cloud::CloudProvider,
        ssh: bool,
    },
}

impl Origin {
    /// Where `endpoint` runs and the route its connection uses now, which is
    /// not always the one its saved address names.
    pub(crate) fn of_endpoint(endpoint: &Endpoint) -> Self {
        let origin = Self::of(&endpoint.connection.target);
        if !origin.routed() {
            return origin;
        }
        endpoint
            .routes
            .as_ref()
            .and_then(|routes| routes.active_entry())
            .map_or(origin, |route| Self::of_route(route.kind))
    }

    const fn of_route(kind: RouteKind) -> Self {
        match kind {
            RouteKind::Lan => Self::Lan,
            RouteKind::Ssh => Self::Ssh,
            RouteKind::Relay => Self::Relay,
            RouteKind::Tailscale => Self::Tailscale,
        }
    }

    /// Whether the mark stands for one of the routes an SSH host has.
    const fn routed(self) -> bool {
        matches!(self, Self::Ssh | Self::Lan | Self::Tailscale | Self::Relay)
    }

    /// What the mark's tooltip says for `endpoint`: the route in use and its
    /// last ping for an SSH host, where the device runs for any other.
    pub(crate) fn tooltip(self, endpoint: &Endpoint) -> String {
        match &endpoint.routes {
            Some(routes) if self.routed() => {
                fl!("sidebar-origin-route", route = routes.active_badge())
            }
            _ => self.describe(),
        }
    }

    pub(crate) fn of(target: &ConnectTarget) -> Self {
        match target {
            ConnectTarget::Local | ConnectTarget::Session { .. } | ConnectTarget::Socket(_) => {
                Self::Local
            }
            ConnectTarget::Wsl { .. } => Self::Wsl,
            #[cfg(feature = "cloud")]
            ConnectTarget::Cloud { provider, .. } => Self::Cloud {
                provider: *provider,
                ssh: false,
            },
            ConnectTarget::Ssh { target, .. } => Self::of_ssh(&host_name(target)),
            // A demo host passes for another machine.
            ConnectTarget::Demo { host } => Self::of_ssh(host),
        }
    }

    fn of_ssh(host: &str) -> Self {
        // `coder config-ssh` names each workspace `<agent>.<workspace>.<owner>.coder`.
        #[cfg(feature = "coder")]
        if host.ends_with(".coder") {
            return Self::Cloud {
                provider: crate::cloud::CloudProvider::Coder,
                ssh: true,
            };
        }
        if sheprd_client::relay_host::host_id(host).is_some() {
            return Self::Relay;
        }
        if host.ends_with(".ts.net") || host.parse().is_ok_and(tailnet) {
            return Self::Tailscale;
        }
        if sheprd_client::classify_ssh_target(host) == RouteKind::Lan {
            return Self::Lan;
        }
        Self::Ssh
    }

    /// The embedded mark, drawn in the row's text color.
    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Local => "icons/computer.svg",
            // Add Device marks SSH hosts and WSL distributions this way too.
            Self::Ssh | Self::Wsl => "icons/terminal.svg",
            Self::Lan => "icons/network/lan.svg",
            Self::Tailscale => "icons/network/tailscale.svg",
            Self::Relay => "icons/globe.svg",
            #[cfg(feature = "cloud")]
            Self::Cloud { provider, .. } => crate::cloud::icon(provider),
        }
    }

    /// What the mark stands for, as its tooltip says it. A cloud provider's
    /// noun is a key the message selects its translated word by.
    pub(crate) fn describe(self) -> String {
        match self {
            Self::Local => fl!("sidebar-origin-local"),
            Self::Ssh => fl!("sidebar-origin-ssh"),
            Self::Lan => fl!("sidebar-origin-lan"),
            Self::Tailscale => fl!("sidebar-origin-tailscale"),
            Self::Relay => fl!("sidebar-origin-relay"),
            Self::Wsl => fl!("sidebar-origin-wsl"),
            #[cfg(feature = "cloud")]
            Self::Cloud {
                provider,
                ssh: false,
            } => fl!(
                "sidebar-origin-cloud",
                provider = crate::cloud::name(provider),
                noun = crate::cloud::noun(provider)
            ),
            #[cfg(feature = "cloud")]
            Self::Cloud {
                provider,
                ssh: true,
            } => fl!(
                "sidebar-origin-cloud-ssh",
                provider = crate::cloud::name(provider),
                noun = crate::cloud::noun(provider)
            ),
        }
    }
}

/// Tailscale's address ranges: 100.64.0.0/10 and fd7a:115c:a1e0::/48.
fn tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, ..] = ip.octets();
            first == 100 && (64..128).contains(&second)
        }
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// The host an SSH target names, lowercased, without its user, port, URL
/// scheme, IPv6 brackets, or trailing root dot.
pub(crate) fn host_name(target: &str) -> String {
    let target = target.trim();
    let target = target.strip_prefix("ssh://").unwrap_or(target);
    let host = target.rsplit_once('@').map_or(target, |(_, host)| host);
    let host = match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or(bracketed),
        None if host.matches(':').count() == 1 => host.split(':').next().unwrap_or(host),
        None => host,
    };
    host.trim().trim_end_matches('.').to_lowercase()
}

#[cfg(test)]
mod tests;
