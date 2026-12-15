//! Each fleet host this computer may reach, kept as a saved device,
//! `USER@r-ID.sheprd.invalid`, which `ssh` reaches through `relay-connect`
//! and the record the daemon wrote from the signed log. A device the fleet
//! saved is forgotten when the fleet no longer lets this computer in
//! there; devices a person saved are never touched.

use super::Fleet;
use gpui::{App, BorrowAppContext};
use sheprd_client::SavedHost;
use sheprd_remote_control::control::fleet::View;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

/// The session saved devices use.
pub(crate) const SESSION: &str = "default";
/// The ids of the devices the fleet saved.
const FILE: &str = "fleet-saved.json";
const MAX_FILE: u64 = 64 * 1024;

/// A fleet host's saved device id: the first 16 bytes of its host id, so
/// saving it again finds the same device.
pub(crate) fn device_id(host: &str) -> Option<String> {
    let id = host.get(..32)?.to_ascii_lowercase();
    sheprd_client::valid_profile_id(&id).then_some(id)
}

fn file() -> Option<PathBuf> {
    crate::remote::state_dir().ok().map(|dir| dir.join(FILE))
}

/// Orders the updates [`keep`] starts: each runs alone, and one started
/// before another that already ran does nothing, so an older view never
/// saves again a device a newer one forgot.
#[derive(Clone, Debug, Default)]
pub(super) struct Saving {
    /// The last update started, on the UI thread.
    started: u64,
    /// The last update that ran.
    ran: Arc<Mutex<u64>>,
}

impl Saving {
    /// Runs `update`, the `number`th started, unless a later one ran.
    /// Blocking: it waits for one that runs now.
    pub(super) fn run(&self, number: u64, update: impl FnOnce()) {
        let mut ran = self.ran.lock().unwrap_or_else(PoisonError::into_inner);
        if *ran >= number {
            return;
        }
        update();
        *ran = number;
    }
}

/// What to do with the saved devices: the fleet's devices to save, and
/// those it saved before and to forget.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Plan {
    /// New devices, or ones whose target moved.
    pub(super) save: Vec<SavedHost>,
    /// The fleet's devices to forget first: gone, or about to be saved
    /// again with a new target.
    pub(super) forget: Vec<String>,
    /// The fleet's devices afterwards.
    pub(super) kept: BTreeSet<String>,
    /// Fleet hosts a device a person saved stands for, by the id each
    /// would have had: the saved device's id.
    pub(super) covered: BTreeMap<String, String>,
}

/// One fleet host the fleet could save as a device, together with its SSH user
/// and trusted SSH host keys so we never write a duplicate beside a saved SSH
/// profile for the same machine and account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WantedHost {
    pub(super) host: SavedHost,
    pub(super) user: Option<String>,
    pub(super) ssh_host_keys: Vec<String>,
}

/// Locally resolved SSH identity (user + trusted host keys) for a non-fleet
/// saved profile, used to prevent cross-account deduplication.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SavedIdentity {
    pub(super) user: Option<String>,
    pub(super) keys: Vec<String>,
}

/// Whether two lists of trusted `TYPE BASE64` SSH host keys share any key.
pub(crate) fn keys_intersect(left: &[String], right: &[String]) -> bool {
    !left.is_empty()
        && left
            .iter()
            .any(|key| right.iter().any(|other| other == key))
}

/// The plan from `before`, the ids the fleet saved, `saved`, every saved
/// device, `saved_identities`, the resolved SSH user and trusted host keys of
/// non-fleet saved devices, and `wanted`. A device a person saved under a
/// wanted id is left alone and never becomes the fleet's. A wanted fleet host
/// whose SSH user and host keys already match a non-fleet saved device is
/// skipped (and any earlier fleet duplicate for it is forgotten), while its
/// relay target remains available as a verified route on that host.
pub(super) fn plan(
    before: &BTreeSet<String>,
    saved: &[SavedHost],
    saved_identities: &HashMap<String, SavedIdentity>,
    wanted: &[WantedHost],
) -> Plan {
    let mut plan = Plan::default();
    let mut active_wanted_ids = BTreeSet::new();
    for entry in wanted {
        let host = &entry.host;
        let ours = before.contains(&host.id);
        let covered_by_existing = saved.iter().find(|saved| {
            !before.contains(&saved.id)
                && saved.id != host.id
                && saved.session == host.session
                && (saved.target == host.target
                    || saved_identities.get(&saved.id).is_some_and(|identity| {
                        identity.user.is_some()
                            && identity.user == entry.user
                            && keys_intersect(&identity.keys, &entry.ssh_host_keys)
                    }))
        });
        if let Some(existing) = covered_by_existing {
            plan.covered.insert(host.id.clone(), existing.id.clone());
            if ours && saved.iter().any(|existing| existing.id == host.id) {
                plan.forget.push(host.id.clone());
            }
            continue;
        }
        active_wanted_ids.insert(host.id.as_str());
        match saved.iter().find(|saved| saved.id == host.id) {
            Some(saved) if saved.target == host.target && saved.session == host.session => {
                if ours {
                    plan.kept.insert(host.id.clone());
                }
            }
            Some(_) if ours => {
                plan.forget.push(host.id.clone());
                plan.save.push(host.clone());
                plan.kept.insert(host.id.clone());
            }
            Some(_) => {}
            None => {
                plan.save.push(host.clone());
                plan.kept.insert(host.id.clone());
            }
        }
    }
    let stale: Vec<String> = before
        .iter()
        .filter(|id| {
            !active_wanted_ids.contains(id.as_str())
                && !plan.forget.contains(id)
                && saved.iter().any(|existing| existing.id == **id)
        })
        .cloned()
        .collect();
    plan.forget.extend(stale);
    plan
}

/// The devices the fleet wants saved: each host in `view` this computer
/// may reach. None in no fleet, so a fleet this computer left has all its
/// devices forgotten.
pub(super) fn wanted(view: Option<&View>) -> Vec<WantedHost> {
    let Some(view) = view else {
        return Vec::new();
    };
    view.hosts
        .iter()
        .filter(|host| !host.held)
        .filter_map(|host| {
            let user = (!host.user.is_empty()).then(|| host.user.clone());
            Some(WantedHost {
                host: SavedHost {
                    id: device_id(&host.id)?,
                    label: host.name.clone(),
                    target: host.target.clone()?,
                    session: SESSION.to_owned(),
                    enabled: true,
                },
                user,
                ssh_host_keys: host.ssh_host_keys.clone(),
            })
        })
        .collect()
}

/// The SSH identity of each fleet host the fleet withholds from this
/// computer (held), which [`wanted`] leaves out: a device a person saved
/// for one must be withheld from relay sharing too ([`held_covers`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HeldHost {
    pub(super) id: String,
    pub(super) user: Option<String>,
    pub(super) ssh_host_keys: Vec<String>,
}

pub(super) fn held(view: Option<&View>) -> Vec<HeldHost> {
    let Some(view) = view else {
        return Vec::new();
    };
    view.hosts
        .iter()
        .filter(|host| host.held)
        .filter_map(|host| {
            Some(HeldHost {
                id: device_id(&host.id)?,
                user: (!host.user.is_empty()).then(|| host.user.clone()),
                ssh_host_keys: host.ssh_host_keys.clone(),
            })
        })
        .collect()
}

/// Which device a person saved stands for each held host: same SSH user
/// and a shared trusted host key. A held host has no relay target to match.
pub(super) fn held_covers(
    saved_identities: &HashMap<String, SavedIdentity>,
    held: &[HeldHost],
) -> BTreeMap<String, String> {
    held.iter()
        .filter_map(|host| {
            let (saved, _) = saved_identities.iter().find(|(_, identity)| {
                identity.user.is_some()
                    && identity.user == host.user
                    && keys_intersect(&identity.keys, &host.ssh_host_keys)
            })?;
            Some((host.id.clone(), saved.clone()))
        })
        .collect()
}

/// Fleet hosts that could not be saved as devices: how many, and why the
/// last one could not, which Settings > Fleet shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unsaved {
    pub(crate) count: usize,
    pub(crate) reason: String,
}

/// Saves the fleet hosts this computer may reach and forgets those it no
/// longer may, on the background executor, then says on the page which
/// could not be saved. Called only after the daemon answered: a view of
/// `None` then means this computer is in no fleet, not that the daemon
/// could not be read.
pub(super) fn keep(cx: &mut App) {
    let wanted = wanted(Fleet::view(cx));
    let held = held(Fleet::view(cx));
    let (saving, number) = cx.update_global::<Fleet, _>(|fleet, _| {
        fleet.saving.started += 1;
        (fleet.saving.clone(), fleet.saving.started)
    });
    let task = cx.background_executor().spawn(async move {
        let mut outcome = None;
        saving.run(number, || {
            outcome = Some(keep_blocking(&wanted, &held).unwrap_or_else(|error| {
                tracing::warn!(%error, "Could not keep the fleet's saved devices");
                let unsaved = Unsaved {
                    count: wanted.len(),
                    reason: error.to_string(),
                };
                (Some(unsaved), BTreeMap::new())
            }));
        });
        outcome
    });
    cx.spawn(async move |cx| {
        // An update a newer one overtook says nothing.
        let Some((unsaved, covered)) = task.await else {
            return;
        };
        cx.update(|cx| {
            Fleet::set_unsaved(cx, unsaved);
            // Each host the fleet lets this computer reach hears its
            // relays and their listen tokens, under the device it shows as.
            cx.update_global::<Fleet, _>(|fleet, _| fleet.covered = covered);
            Fleet::share_relays(cx);
        });
    })
    .detach();
}

/// Saves and forgets as [`plan`] says. The fleet's devices afterwards are
/// those saved, so one that could not be saved is tried again on the next
/// change rather than counted as saved. Says which could not be saved, and
/// which fleet hosts a device a person saved stands for.
fn keep_blocking(
    wanted: &[WantedHost],
    held: &[HeldHost],
) -> crate::Result<(Option<Unsaved>, BTreeMap<String, String>)> {
    let Some(file) = file() else {
        return Ok((None, BTreeMap::new()));
    };
    let before: BTreeSet<String> = crate::state_file::read(&file, MAX_FILE)?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let saved = sheprd_client::load_saved_hosts(false)?;
    // Fill in any missing SSH host keys from the daemon's known_hosts.d file
    // (for older daemons whose Fleet View does not carry `ssh_host_keys` yet).
    let wanted: Vec<WantedHost> = wanted
        .iter()
        .map(|entry| {
            let ssh_host_keys = if entry.ssh_host_keys.is_empty() {
                sheprd_client::known_host_keys(&entry.host.target).unwrap_or_default()
            } else {
                entry.ssh_host_keys.clone()
            };
            let user = entry.user.clone().or_else(|| {
                sheprd_client::resolve_destination(&entry.host.target)
                    .ok()
                    .map(|destination| destination.user)
            });
            WantedHost {
                host: entry.host.clone(),
                user,
                ssh_host_keys,
            }
        })
        .collect();
    let saved_identities: HashMap<String, SavedIdentity> = saved
        .iter()
        .filter(|host| !before.contains(&host.id) && host.session == SESSION)
        .filter_map(|host| {
            let keys = sheprd_client::known_host_keys(&host.target).ok()?;
            if keys.is_empty() {
                return None;
            }
            let user = sheprd_client::resolve_destination(&host.target)
                .ok()
                .map(|destination| destination.user);
            Some((host.id.clone(), SavedIdentity { user, keys }))
        })
        .collect();
    let mut plan = plan(&before, &saved, &saved_identities, &wanted);
    plan.covered.extend(held_covers(&saved_identities, held));
    for id in &plan.forget {
        if let Err(error) = crate::menu::devices::setup::remove(id) {
            tracing::warn!(%error, "Could not forget a fleet host");
            // Tried again on the next change.
            plan.kept.insert(id.clone());
        }
    }
    let mut unsaved: Option<Unsaved> = None;
    for host in &plan.save {
        if let Err(error) = sheprd_client::store_saved_host(false, host) {
            tracing::warn!(%error, "Could not save a fleet host");
            plan.kept.remove(&host.id);
            let count = unsaved.as_ref().map_or(0, |unsaved| unsaved.count) + 1;
            unsaved = Some(Unsaved {
                count,
                reason: error.to_string(),
            });
        }
    }
    crate::state_file::write(&file, &plan.kept)?;
    Ok((unsaved, plan.covered))
}
