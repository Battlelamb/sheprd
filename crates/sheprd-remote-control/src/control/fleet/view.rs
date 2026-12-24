//! The fleet as Settings, `sheprd fleet`, and `sheprd remote status`
//! show it: plain fields, ids in hex, nothing secret.

use super::{HostKind, Kind, Log, MemberId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub fleet: String,
    /// This device's member id.
    pub me: String,
    pub members: Vec<MemberView>,
    pub hosts: Vec<HostView>,
    /// Members removed, ever.
    pub removed: usize,
    /// Members flagged for signing in two places.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equivocating: Vec<String>,
    /// Members cut off by a removal whose history has not arrived.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suspended: Vec<String>,
    /// Operations waiting for their parents.
    pub pending: usize,
    /// The log's heads, hex: Sheprd syncs a machine again when they move.
    #[serde(default)]
    pub heads: Vec<String>,
    /// Current heads plus exponentially spaced ancestors, hex, for sync
    /// negotiation so divergent peers locate a common ancestor without
    /// restarting from operation 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locators: Vec<String>,
    /// The host this computer is in the fleet as, hex, when it holds the
    /// log as a shared host rather than as a member: `me` is then in no
    /// member list, and that is no removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosted: Option<String>,
    /// The hosts of computer members this computer's daemon synced the
    /// log with inside the relay tunnel lately, hex (`fleet::spread`):
    /// Sheprd leaves those to the daemon rather than syncing them over SSH.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tunneled: Vec<String>,
    /// The members online as this computer's daemon knows, hex: itself,
    /// those it keeps a session open with, and those its anchor says are
    /// connected to it (`fleet::spread`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub online: Vec<String>,
    /// The member id (hex) of the current Fleet v2 anchor as this computer's
    /// daemon chose it (`fleet::spread`); absent on older daemons or before
    /// the sync loop has placed the tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// The member id (hex) this computer currently follows in the Fleet v2
    /// sync tree (`fleet::spread`), when it is not the root anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_parent: Option<String>,
    /// The member ids (hex) that currently keep an open inbound `follow`
    /// stream directly to this computer (`fleet::spread`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followers: Vec<String>,
    /// The relay endpoint URL last used by an active or recent tunnel with
    /// each fleet host, keyed by host id (hex). Absent on older daemons.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub active_relays: std::collections::BTreeMap<String, String>,
    /// This computer's log refuses changes because it is full, as its
    /// daemon saw since it started. Absent when it is not, and on older
    /// daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<FullView>,
    /// Other members' logs start from checkpoints this one keeps refusing,
    /// as its daemon saw since it started: the fleet split, and neither
    /// side takes the other's changes. Absent when it has not, and on
    /// older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<SplitView>,
    /// Since when, in Unix milliseconds, operations have waited here for
    /// parents that never came. Absent until they waited long, and on
    /// older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stuck_since_ms: Option<u64>,
}

/// The checkpoints a log keeps refusing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SplitView {
    /// The first refusal, in Unix milliseconds.
    pub since_ms: u64,
    /// The latest refusal, in Unix milliseconds.
    pub last_ms: u64,
    /// The checkpoint this log starts from, hex; none for a whole log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The latest checkpoints refused, hex, at most eight.
    pub others: Vec<String>,
    /// Why the latest was refused.
    pub reason: String,
}

/// Since when a log has refused changes for being full, and how often.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FullView {
    /// The first refusal since the log last took a change, in Unix
    /// milliseconds.
    pub since_ms: u64,
    /// The latest refusal, in Unix milliseconds.
    pub last_ms: u64,
    /// Changes refused since `since_ms`.
    pub refusals: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MemberView {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted_by: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HostView {
    pub id: String,
    pub name: String,
    pub kind: HostKind,
    pub user: String,
    pub added_by: String,
    /// The computer members allowed on it.
    pub grants: Vec<String>,
    pub relays: Vec<String>,
    /// What this device's `ssh` reaches it as, `USER@r-ID.sheprd.invalid`,
    /// when the fleet lets it in there; through `relay-connect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The same machine on this device's local network,
    /// `USER@d-ID.sheprd.invalid`, when the fleet lets it in there and its
    /// signed record lists local addresses; also through `relay-connect`,
    /// straight to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_target: Option<String>,
    /// The host's trusted SSH host keys (`TYPE BASE64`), from its signed
    /// record: used to match a fleet host against saved SSH profiles so one
    /// machine is not duplicated in the sidebar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ssh_host_keys: Vec<String>,
    pub rev: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flagged: bool,
}

impl View {
    /// `log` as member `me` sees it, with `suspended` members cut off.
    #[must_use]
    pub fn of(log: &Log, me: &MemberId, suspended: &[MemberId]) -> Self {
        let state = log.state();
        Self {
            fleet: log.fleet().to_string(),
            me: me.to_string(),
            members: state
                .members
                .iter()
                .map(|(id, member)| MemberView {
                    id: id.to_string(),
                    name: member.bundle.name.clone(),
                    kind: member.bundle.kind,
                    admitted_by: member.admitted_by.map(|by| by.to_string()),
                })
                .collect(),
            hosts: state
                .hosts
                .iter()
                .map(|(id, host)| HostView {
                    id: id.to_string(),
                    name: host.intro.name.clone(),
                    kind: host.intro.kind,
                    user: host.intro.user.clone(),
                    added_by: host.added_by.to_string(),
                    grants: state
                        .grants(id)
                        .iter()
                        .filter(|member| !suspended.contains(member))
                        .map(ToString::to_string)
                        .collect(),
                    relays: host.record.relays.clone(),
                    target: state
                        .allowed(id, me)
                        .then(|| target(&host.intro.user, &host.record.route))
                        .flatten(),
                    direct_target: state
                        .allowed(id, me)
                        .then(|| target(&host.intro.user, &host.record.route))
                        .flatten()
                        .filter(|_| !host.record.direct.is_empty())
                        .and_then(|target| {
                            sheprd_client::relay_host::direct_target_for_relay(&target)
                        }),
                    ssh_host_keys: host.record.ssh_host_keys.clone(),
                    rev: host.record.rev,
                    held: host.held,
                    flagged: host.flagged,
                })
                .collect(),
            removed: state.tombstones.len(),
            equivocating: state.equivocating.iter().map(ToString::to_string).collect(),
            suspended: suspended.iter().map(ToString::to_string).collect(),
            pending: log.pending(),
            heads: log.heads().iter().map(ToString::to_string).collect(),
            locators: log
                .sync_locators(super::sync::MAX_LOCATORS)
                .iter()
                .map(ToString::to_string)
                .collect(),
            hosted: None,
            tunneled: Vec::new(),
            online: Vec::new(),
            anchor: None,
            follow_parent: None,
            followers: Vec::new(),
            active_relays: std::collections::BTreeMap::new(),
            full: None,
            split: None,
            stuck_since_ms: None,
        }
    }
}

/// `USER@r-ID.sheprd.invalid` for the host whose relay route is `route`:
/// the name `relay-connect` dials it by (`sheprd_client::relay_host`).
fn target(user: &str, route: &str) -> Option<String> {
    let route = sheprd_relay::RouteId::parse(route)?;
    let id: String = route.as_bytes()[..sheprd_client::relay_host::ID_LEN / 2]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(format!(
        "{user}@{}",
        sheprd_client::relay_host::host_name(&id)
    ))
}

#[cfg(test)]
mod tests;
