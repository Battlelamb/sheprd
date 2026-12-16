//! The remote control port in Linux's firewalld. While remote control runs,
//! phones reach this computer only where firewalld lets the port through.
//! Sheprd opens it when remote control turns on and moves it when the port
//! or the listening interface changes, through `firewall-cmd` elevated with
//! `pkexec`, whose authentication dialog the person answers; turning remote
//! control off closes the rule again.
//!
//! The work runs in two phases, because the change ends in a system password
//! dialog and a person should never meet one unannounced: [`plan`] decides
//! what a config needs — asking systemd whether firewalld runs, reading the
//! record, elevating nothing — and the app shows what it will do and asks
//! first. Only an approval runs
//! [`apply`], which plans again so the change is the one the settings need
//! now, however the world moved in between.
//!
//! What firewalld holds is remembered in a small record file in the state
//! directory ([`RECORD`]), so a moved port removes the rule the record
//! names and a restart knows the port is already open: the rules are only
//! raised again while the record disagrees with the settings. The record
//! names the port, the interfaces its traffic arrives on, the zones its
//! rule stands in, and the bind it was raised for, so a changed listening
//! interface — a laptop moving from Wi-Fi to Ethernet, a phone's network
//! reaching the computer another way — raises the rule again where the new
//! traffic arrives, rather than leaving it standing in zones the new
//! traffic never reaches. The record is written once every change went
//! through, so a failure is tried again as it stands; a rezone that fails
//! taking the old zones down records every zone the rule stands in before
//! it closes them, so a later disable or port change still finds them all.
//! A permanent add that gave up at its deadline may still be landing —
//! firewalld finishes a request even when the client that sent it is
//! killed before the reply comes back — so the zone it may stand in is
//! recorded under no bind, and a later close or the next sync takes the
//! rule down rather than leaving it standing untracked.
//!
//! A rule goes into the zones its traffic arrives in, which are not always
//! firewalld's default one: a daemon bound to one address is served by the
//! interfaces holding that address — an unspecified address, `0.0.0.0` or
//! `::`, listens on every interface and is served by every one of them —
//! and a daemon listening on every interface by every interface outside
//! traffic can arrive on — not the
//! loopback, which firewalld does not filter, and not a bridge joining only
//! the computer's own containers and VMs together: a bridge with a physical
//! port behind it connects to the outside network and keeps the rule.
//! firewalld may give any of them a zone of its own, so the rule is raised
//! in each of those zones rather than in one zone the traffic may never
//! reach. Where the rule goes into firewalld's default zone, the record
//! names that zone rather than leaving it unnamed: the default may change
//! after the rule goes up, and a close that omits `--zone` would then take
//! the rule down in the wrong zone and leave the real opening standing.
//! The zones are remembered beside the port, so a move or a close takes
//! the rule out of every zone it actually stands in.
//!
//! Whether firewalld runs is asked of systemd, never of firewalld:
//! `systemctl is-active` reads systemd's own record, while
//! `firewall-cmd --state` reads a firewalld D-Bus property that firewalld
//! 2.0 and newer guard with polkit's configuration action — a read that
//! answers with the system password dialog. The plan runs no `firewall-cmd`
//! at all, so nothing it does can raise one.
//!
//! Every run of `firewall-cmd` gives up after [`DEADLINE`], the
//! authentication dialog included. A failure is advisory: the caller logs
//! it and warns in Settings, while remote control itself keeps serving
//! loopback and networks firewalld already lets through. firewalld absent
//! or not running is not a failure — most Linux computers do not run it,
//! and the plan then asks for nothing. Off Linux there is no firewalld at
//! all.

// Off Linux only the types and the two entry points exist, so everything
// below them is dead there. The tests reach it on every platform, since the
// plan and the change take their commands as closures.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod error;
mod record;
mod undo;

pub use error::{Error, Result};

use crate::app::config::{Bind, RemoteConfig};
use crate::app::firewall;
use record::{read, remove, write};
use std::{ffi::OsStr, ffi::OsString, fs, net::IpAddr, path::Path};
use undo::{Raised, take_back, undo_raised};

/// firewalld's command line client. Its absence means firewalld is not
/// installed, which is none of Sheprd's business.
const FIREWALL_CMD: &str = "/usr/bin/firewall-cmd";
/// Asks systemd whether firewalld runs. The plan asks this rather than
/// `firewall-cmd --state`, whose D-Bus read polkit guards as a configuration
/// change and so answers with the system password dialog.
const SYSTEMCTL: &str = "/usr/bin/systemctl";
/// Elevates the changes: `firewall-cmd` needs root, and `pkexec` shows the
/// person the authentication dialog, as Sheprd's updater's does.
#[cfg(target_os = "linux")]
const PKEXEC: &str = "/usr/bin/pkexec";
/// How long one run of `firewall-cmd` may take, the authentication dialog
/// included.
#[cfg(target_os = "linux")]
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
/// `firewall-cmd`'s exit code when the rule already stands.
const ALREADY_ENABLED: i32 = 11;
/// `firewall-cmd`'s exit code when there is no rule to remove.
const NOT_ENABLED: i32 = 12;
/// How much of a failed run's output its message keeps.
const MESSAGE_LIMIT: usize = 512;
/// What `firewall-cmd` answers for an interface firewalld binds to no zone.
const NO_ZONE: &str = "no zone";
/// The record file in the state directory: the port firewalld last holds
/// open for remote control, the interfaces its traffic arrives on, the zones
/// its rule stands in, and the bind it was raised for. Read and written in
/// [`record`].
const RECORD: &str = "firewalld-port";
/// The record's temporary file beside it: a new record is written here
/// first and then renamed over the saved one, so a write that fails halfway
/// never leaves the saved record emptied or incomplete while the rules it
/// names still stand.
const RECORD_TMP: &str = "firewalld-port.tmp";

/// What the sync would do for a config, if anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// firewalld is not installed or not running: nothing to change.
    NotApplicable,
    /// The rules already match the settings: nothing to change.
    Unchanged,
    /// A change is needed, and needs the person's approval before it runs.
    Approval(Change),
}

/// The change an approval grants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Open `port` for remote control.
    Open { port: u16 },
    /// Move the rule from `from` to `to`.
    Move { from: u16, to: u16 },
    /// Raise the rule for `port` again in the zones the settings' traffic
    /// arrives in: the port stands, but the interface it listens on moved,
    /// so the rule leaves the zones it stands in for the new ones.
    Rezone { port: u16 },
    /// Close the rule that named `port`.
    Close { port: u16 },
}

/// One run of `firewall-cmd`: its exit code, and both its streams as one
/// text.
struct Run {
    code: Option<i32>,
    text: String,
}

/// Decides what `config` needs of firewalld, without elevating anything:
/// whether firewalld runs is asked of systemd, and the record only read. No
/// `firewall-cmd` runs, so nothing here can raise a password dialog.
/// Blocking on the state check alone, which is a quick local query.
pub fn plan(state_dir: &Path, config: &RemoteConfig) -> Result<Plan> {
    #[cfg(target_os = "linux")]
    {
        if !Path::new(FIREWALL_CMD).is_file() {
            return Ok(Plan::NotApplicable);
        }
        plan_with(state_dir, config, &arrival_interfaces(config.bind), state)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // firewalld is a Linux firewall; off Linux it never runs, and the
        // core stays compiled and tested everywhere.
        let _ = (state_dir, config);
        Ok(Plan::NotApplicable)
    }
}

/// Carries out an approved change, planning again so it is the one the
/// settings need now: what stands in firewalld's way may have moved while
/// the person weighed the approval, and the settings, not the dialog's
/// words, say what is needed. A plan that disagrees with `approved` is
/// logged, for the record of what the person agreed to and what ran. The
/// change that runs is the one planned now. Blocking: a change may wait on
/// the person at the `pkexec` dialog, up to [`DEADLINE`] per run.
pub fn apply(state_dir: &Path, config: &RemoteConfig, approved: &Change) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        // The rule goes into the zones of the interfaces its traffic
        // arrives on, which the bind names: the ones holding a bound
        // address, or for a daemon on every interface every interface
        // that has an address. The plan checks them against the record,
        // and the change raises the rule in their zones and records them.
        let interfaces = arrival_interfaces(config.bind);
        match plan_with(state_dir, config, &interfaces, state)? {
            Plan::Approval(change) => {
                if &change != approved {
                    tracing::warn!(
                        ?approved,
                        ?change,
                        "The approved firewalld change is stale; the settings need a different one"
                    );
                }
                apply_with(state_dir, change, &interfaces, config.bind, run)?;
                tracing::info!(?change, "firewalld now holds the rule remote control needs");
                Ok(())
            }
            // The world moved while the person weighed the approval, so the
            // settings need nothing now: nothing ran, and nothing is claimed.
            other => {
                tracing::debug!(?other, "firewalld needs no change once approved");
                Ok(())
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Nothing is ever planned off Linux, so nothing is ever applied.
        let _ = (state_dir, config, approved);
        Ok(())
    }
}

/// The plan's decisions, with the state check through `state` — which asks
/// whether firewalld runs and answers nothing else, so the plan can never
/// reach firewalld itself:
///
/// - firewalld not running: nothing to change.
/// - Off while the record names a port: close that port's rule.
/// - On while the record agrees with the port, the bind, and the
///   interfaces its traffic arrives on: nothing to change.
/// - On otherwise: open the configured port, moving the rule the record
///   names, if any, out of the way; a port that stands while the listening
///   interface moved is raised again in the zones the new traffic arrives
///   in.
///
/// The arrival interfaces are checked because a record's zones only ever
/// proved where the rule stood when it went up: a laptop that moves from
/// Wi-Fi to Ethernet leaves a record whose port and bind still match while
/// the traffic now arrives on interfaces the rule was not raised for, and
/// phones on the new network stay blocked until the plan raises the rule
/// again where they arrive. The check covers the interfaces themselves: a
/// zone an interface moves to, with the interface set unchanged, is a
/// change firewalld alone knows, and the plan runs no `firewall-cmd` to ask
/// — only the next change that re-settles the zones, a moved port or a
/// changed interface set, can set it right.
fn plan_with(
    state_dir: &Path,
    config: &RemoteConfig,
    interfaces: &[String],
    state: impl FnOnce() -> Result<Run>,
) -> Result<Plan> {
    if state()?.code != Some(0) {
        return Ok(Plan::NotApplicable);
    }
    let recorded = read(state_dir)?;
    if !config.enabled {
        return Ok(match recorded {
            None => Plan::Unchanged,
            Some(recorded) => Plan::Approval(Change::Close {
                port: recorded.port,
            }),
        });
    }
    if recorded.as_ref().is_some_and(|recorded| {
        recorded.port == config.port
            && recorded.bind == Some(config.bind)
            && recorded
                .interfaces
                .as_deref()
                .is_some_and(|raised| same_interfaces(raised, interfaces))
    }) {
        return Ok(Plan::Unchanged);
    }
    Ok(Plan::Approval(match recorded {
        None => Change::Open { port: config.port },
        Some(recorded) if recorded.port != config.port => Change::Move {
            from: recorded.port,
            to: config.port,
        },
        // The port stands, but the settings now listen on other interfaces,
        // or the record cannot say which interfaces its rule serves — one
        // an older Sheprd wrote names none — so the rule leaves the zones it
        // stands in for the zones the traffic arrives in now. A record
        // naming no bind is raised the same way.
        Some(_) => Change::Rezone { port: config.port },
    }))
}

/// Whether the interfaces the record was raised for and the ones the
/// settings' traffic now arrives on are the same interfaces, whatever order
/// each lists them in: the plan reads the record's zones as still true only
/// while the traffic still arrives where the rule was raised for it.
fn same_interfaces(recorded: &[String], current: &[String]) -> bool {
    recorded.len() == current.len()
        && recorded
            .iter()
            .all(|name| current.iter().any(|other| other == name))
}

/// Carries out `change` in firewalld's runtime and permanent configuration,
/// then sets the record to what firewalld now holds. `interfaces` are the
/// ones the rule's traffic might arrive on, so it can be raised in the zones
/// firewalld gives them. A rule already in the state asked for counts as
/// done, so a retry never fails on its own success, and a failure leaves the
/// record as it stands for the next try.
fn apply_with(
    state_dir: &Path,
    change: Change,
    interfaces: &[String],
    bind: Bind,
    mut run: impl FnMut(&[&OsStr]) -> Result<Run>,
) -> Result<()> {
    match change {
        Change::Open { port } => {
            let zones = zones_for(&mut run, interfaces);
            let raised = match open_in_zones(&mut run, &zones, port) {
                Ok(raised) => raised,
                Err(source) => {
                    // A permanent add that gave up at its deadline may
                    // still be landing: record the zone under no bind, so
                    // the plan raises the rule again and a later turn-off
                    // takes it down, instead of leaving a rule that stands
                    // with nothing tracking it.
                    let _ = record_uncertain(state_dir, port, interfaces, &source, &[]);
                    return Err(source);
                }
            };
            // The record must name the rule that now stands: if it cannot
            // be written, the raises come back down, so a failed write
            // leaves no port open that nothing tracks.
            if let Err(source) = write(state_dir, port, interfaces, &zones, Some(bind)) {
                return Err(take_back(&mut run, port, &raised, source));
            }
            Ok(())
        }
        Change::Move { from, to } => move_rule(state_dir, from, to, interfaces, bind, &mut run),
        // The port stands and only the interface it listens on moved: the
        // rule is raised in the zones the new traffic arrives in before the
        // old ones come down, so the port never goes down mid-change.
        Change::Rezone { port } => move_rule(state_dir, port, port, interfaces, bind, &mut run),
        Change::Close { port } => {
            let stood = read(state_dir)?
                .map(|recorded| recorded.zones)
                .unwrap_or_default();
            close_in_zones(&mut run, &stood, port)?;
            remove(state_dir)
        }
    }
}

/// Moves the rule from `from` to `to`: the old one out of the zones the
/// record names, the new one into the zones the settings' traffic arrives
/// in. A rezone — the listening interface moved under a port that stands —
/// is a move whose two ports are the same, and it raises before it closes,
/// so the port never goes down mid-change.
fn move_rule(
    state_dir: &Path,
    from: u16,
    to: u16,
    interfaces: &[String],
    bind: Bind,
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
) -> Result<()> {
    let zones = zones_for(run, interfaces);
    // The old rule stands in the zones the record names, which are where
    // the last change put it and need not be the zones the settings would
    // ask for now: a bind that moved with the port would otherwise leave
    // the old rule open in the zones it was raised in, and no later change
    // would ever take it down.
    let recorded = read(state_dir)?;
    let from_zones = match &recorded {
        Some(recorded) => recorded.zones.clone(),
        None => Vec::new(),
    };
    if from == to {
        // A rezone raises before it closes, so the port never goes down
        // mid-change: the new zones' rules go up while the old ones still
        // stand, and only then do the old zones the new ones do not need
        // come down. A zone in both sets keeps the rule standing and is
        // left alone — a bare record's rule stands in firewalld's default
        // zone, and a named zone naming that same zone is that one rule.
        // A rezone whose zones cannot be told apart waits for the next
        // sync rather than raising.
        let stale = stale_zones(run, &from_zones, &zones)?;
        let raised = match open_in_zones(run, &zones, to) {
            Ok(raised) => raised,
            Err(source) => {
                // A permanent add may still be landing in one of the new
                // zones while the old ones still stand: record the old
                // zones and the uncertain one under no bind, so the plan
                // raises the rule again and a later turn-off takes it all
                // down.
                let _ = record_uncertain(state_dir, to, interfaces, &source, &from_zones);
                return Err(source);
            }
        };
        // The record names every zone the rule now stands in, under no
        // bind, before the old zones come down: if that close fails, a
        // later disable or port change still finds every zone the rule
        // stands in, and the plan raises it again — a record naming no
        // bind is raised again — so the unfinished close is retried
        // however the bind and the interfaces stand. The final record
        // below narrows it to the zones the rule should stand in once the
        // close landed.
        let mut standing = zones.clone();
        for zone in &from_zones {
            if !standing.contains(zone) {
                standing.push(zone.clone());
            }
        }
        // The interim record must land before the old zones come down: if
        // it cannot be written, the raises come back down, so a failed
        // write leaves no rule standing that nothing names.
        if let Err(source) = write(state_dir, to, interfaces, &standing, None) {
            return Err(take_back(run, to, &raised, source));
        }
        close_in_zones(run, &stale, from)?;
        // The final record narrows the interim one to the zones the rule
        // should stand in. If it cannot be written, the interim record
        // already names every zone the rule stands in — a later disable or
        // port change still finds them all — and the next sync finishes.
        write(state_dir, to, interfaces, &zones, Some(bind))
    } else {
        // The old rule goes before the new one, so a failure in between
        // leaves the record naming a closed port rather than one left open
        // with no record. The new port opens last, so nothing can strand it
        // open for a later turn-off to miss, and the next sync finishes the
        // move; a move that fails after the old rule is down leaves remote
        // control portless until the next sync retries it.
        close_in_zones(run, &from_zones, from)?;
        let raised = match open_in_zones(run, &zones, to) {
            Ok(raised) => raised,
            Err(source) => {
                // The old rule is down and a permanent add for the new
                // port may still be landing: record the new port in the
                // zone under no bind, so the plan raises it again and a
                // later turn-off takes it down.
                let _ = record_uncertain(state_dir, to, interfaces, &source, &[]);
                return Err(source);
            }
        };
        // The final record must name the new port: if it cannot be
        // written, the raises come back down, so the record keeps naming
        // the closed old port rather than stranding the new one open.
        if let Err(source) = write(state_dir, to, interfaces, &zones, Some(bind)) {
            return Err(take_back(run, to, &raised, source));
        }
        Ok(())
    }
}

/// Records the zone a permanent add that gave up at its deadline may still
/// have raised the port in, under no bind: the deadline kills the caller,
/// not the change — firewalld finishes a request even when the client that
/// sent it is killed before the reply comes back — so the rule may stand
/// with nothing tracking it. A record naming no bind is raised again by the
/// plan and taken down by a later close, whichever way the add landed.
/// `keep` names the zones an unfinished rezone's record must keep naming
/// beside the uncertain one. Best effort: a record that cannot be written
/// leaves the error for the caller to surface.
fn record_uncertain(
    state_dir: &Path,
    port: u16,
    interfaces: &[String],
    source: &Error,
    keep: &[Option<String>],
) -> Result<()> {
    let Error::Unknown { zone, .. } = source else {
        return Ok(());
    };
    let mut named = keep.to_vec();
    if !named.contains(zone) {
        named.push(zone.clone());
    }
    write(state_dir, port, interfaces, &named, None)
}

/// The zones the old rule stands in that the new zones do not also cover:
/// a zone in both sets keeps the rule standing, and taking it down would
/// remove the rule the rezone just raised. A rezone whose zones cannot be
/// told apart — an unnamed entry on one side, and firewalld's default zone
/// not had on the other — waits for the next sync rather than raising: a
/// guess could take down the rule it just raised, or forget one that stands
/// in the default zone.
fn stale_zones(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    from: &[Option<String>],
    to: &[Option<String>],
) -> Result<Vec<Option<String>>> {
    // A `None` entry names firewalld's default zone, and a named entry
    // naming that same zone is that one rule, so firewalld is asked which
    // zone the default is — but only when one of the sets holds a `None`
    // the name would tell apart. Without the name the two cannot be told
    // apart, and the rezone waits.
    let default = if from.iter().any(Option::is_none) || to.iter().any(Option::is_none) {
        match default_zone(run) {
            Some(default) => Some(default),
            None => {
                return Err(Error::Failed {
                    program: FIREWALL_CMD,
                    message: "firewalld would not say its default zone, so an old rule raised \
                              there cannot be told from the new zones; the rezone waits for the \
                              next sync"
                        .to_owned(),
                });
            }
        }
    } else {
        None
    };
    Ok(from
        .iter()
        .filter(|zone| {
            !to.iter()
                .any(|other| same_zone(zone, other, default.as_deref()))
        })
        .cloned()
        .collect())
}

/// Whether two zone entries name the same zone: two named zones by name,
/// two `None`s always, and a `None` — firewalld's default zone — against a
/// named one only when the default zone is that name. The rezone waits
/// rather than raise when the default is not had and a `None` needs telling
/// apart, so the unknown-default arm only stands as a fallback.
fn same_zone(a: &Option<String>, b: &Option<String>, default: Option<&str>) -> bool {
    match (a, b) {
        (Some(one), Some(other)) => one == other,
        (None, None) => true,
        (Some(name), None) | (None, Some(name)) => match default {
            Some(default) => default == name.as_str(),
            None => true,
        },
    }
}

/// Raises `port` in every zone of `zones`, so the rule lands wherever the
/// traffic arrives. An open that fails in one zone undoes the zones this
/// attempt raised before it — and only the halves it added there — so the
/// failed open leaves nothing behind, the promise a single-zone open keeps,
/// while a rule that stood before it, one the person raised by hand or an
/// older run left without a record, is left alone. It returns what the
/// attempt added in each zone, so a caller that then fails — a record it
/// cannot write — can take the raises back down without touching a rule
/// that already stood.
fn open_in_zones(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    zones: &[Option<String>],
    port: u16,
) -> Result<Vec<(Option<String>, Raised)>> {
    // The zones this attempt added its own rules in, and the halves it
    // added: only these come down when a later zone fails.
    let mut raised: Vec<(Option<String>, Raised)> = Vec::new();
    for zone in zones {
        match change_port(run, zone.as_deref(), port, true) {
            Ok(added) => {
                if added.permanent || added.runtime {
                    raised.push((zone.clone(), added));
                }
            }
            Err(error) => {
                // Best effort, but not silently: an undo that fails leaves
                // those rules standing, and the error names them rather than
                // leaving them stranded for a reload to open.
                let mut undo_failed: Vec<String> = Vec::new();
                for (stood, added) in &raised {
                    if let Err(source) = undo_raised(run, stood, port, *added) {
                        undo_failed.push(source.to_string());
                    }
                }
                return Err(match undo_failed.is_empty() {
                    false => Error::Stranded {
                        port,
                        undo: undo_failed.join("; "),
                        cause: Box::new(error),
                    },
                    true => error,
                });
            }
        }
    }
    Ok(raised)
}

/// Takes `port` down in every zone of `zones`, so a close or a move removes
/// the rule from every zone it actually stands in.
fn close_in_zones(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    zones: &[Option<String>],
    port: u16,
) -> Result<()> {
    for zone in zones {
        change_port(run, zone.as_deref(), port, false)?;
    }
    Ok(())
}

/// The interfaces traffic for `bind` might arrive on, so a rule can be
/// raised in the zones firewalld gives them: the interfaces holding a bound
/// address, or, for a daemon listening on every interface, every interface
/// outside traffic can arrive on. An unspecified address — `0.0.0.0` or
/// `::` — listens on every interface, as `all` does, and is served by all
/// of them. An empty list means there is no interface to ask about, and the
/// rule goes into firewalld's default zone.
fn arrival_interfaces(bind: Bind) -> Vec<String> {
    match bind {
        Bind::All => every_interface(),
        // An unspecified address listens on every interface, so the rule
        // goes in every zone outside traffic arrives in, not only in
        // firewalld's default one.
        Bind::Address(address) if address.is_unspecified() => every_interface(),
        Bind::Address(address) => interfaces_holding(address),
    }
}

/// The zones a rule goes into: every zone firewalld gives one of the
/// `interfaces`, so the rule lands wherever the traffic arrives. Two
/// interfaces firewalld puts in one zone take one rule between them, and an
/// interface whose zone cannot be had — a query that fails, or one naming no
/// zone — leaves the rule in firewalld's default zone as well, rather than
/// missing: a zone firewalld will not say never misses a rule it would have
/// raised anyway. The list is never empty: with no interface to ask about,
/// the rule goes into firewalld's default zone, where it would have gone
/// anyway. An entry standing for that default zone is named with
/// firewalld's own answer when firewalld will say it, so the record — and
/// every change that follows it — takes the rule down in the zone it
/// actually stands in, even after firewalld's default has moved on.
fn zones_for(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    interfaces: &[String],
) -> Vec<Option<String>> {
    let mut zones: Vec<Option<String>> = Vec::new();
    for interface in interfaces {
        let zone = asked_zone(run, &format!("--get-zone-of-interface={interface}"));
        let known = zones.iter().any(|other| match (other, &zone) {
            (Some(theirs), Some(mine)) => theirs == mine,
            (None, None) => true,
            _ => false,
        });
        if !known {
            zones.push(zone);
        }
    }
    if zones.is_empty() {
        zones.push(None);
    }
    // An unnamed entry stands for firewalld's default zone, where the rule
    // is raised without `--zone`: name it when firewalld will say, so the
    // record follows the rule to the zone it stands in even after
    // firewalld's default has moved on. A default firewalld will not say
    // leaves the entry unnamed, and a change that cannot tell the zones
    // apart waits for the next sync.
    let default = if zones.iter().any(Option::is_none) {
        default_zone(run)
    } else {
        None
    };
    if let Some(default) = default {
        for zone in &mut zones {
            if zone.is_none() {
                *zone = Some(default.clone());
            }
        }
        // Naming the default can name a zone the list already holds: one
        // rule stands in it, not two.
        let mut named: Vec<Option<String>> = Vec::with_capacity(zones.len());
        for zone in zones {
            let known = named.iter().any(|other| match (other, &zone) {
                (Some(theirs), Some(mine)) => theirs == mine,
                _ => false,
            });
            if !known {
                named.push(zone);
            }
        }
        zones = named;
    }
    zones
}

/// What `firewall-cmd` answers for a zone query, trimmed, or `None` when it
/// would not answer: a zone firewalld will not say leaves the rule where it
/// would have gone anyway, rather than missing.
fn asked_zone(run: &mut impl FnMut(&[&OsStr]) -> Result<Run>, query: &str) -> Option<String> {
    let asked = run(&[OsStr::new(query)]).ok()?;
    if asked.code != Some(0) {
        return None;
    }
    let zone = asked.text.trim();
    (!zone.is_empty() && zone != NO_ZONE).then(|| zone.to_owned())
}

/// The name of firewalld's default zone: a rule raised without `--zone`
/// stands there, and only the name tells whether a named zone is that same
/// rule. `None` when firewalld will not say, and a `None` zone entry is
/// then left standing rather than taken down on a guess.
fn default_zone(run: &mut impl FnMut(&[&OsStr]) -> Result<Run>) -> Option<String> {
    asked_zone(run, "--get-default-zone")
}

/// The names of the interfaces `keep` holds, in order and without repeats:
/// one interface can hold several addresses, and a rule is raised once per
/// interface, not once per address.
fn interface_names(mut keep: impl FnMut(&if_addrs::Interface) -> bool) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        if keep(&interface) && !names.contains(&interface.name) {
            names.push(interface.name);
        }
    }
    names
}

/// Whether traffic from outside the computer can arrive on `name`, so a
/// rule raised for it can do work: not on the loopback, which firewalld
/// does not filter and remote control serves without a rule, and not on a
/// bridge joining only the computer's own containers and VMs together
/// rather than reaching a phone. The kernel is asked which interfaces are
/// bridges — `/sys/class/net/<name>/bridge/` stands for a bridge device —
/// so the answer holds whatever a bridge is named, docker0 or virbr0 or a
/// compose network, and an interface the kernel says nothing about is left
/// in, since a rule for it can only help.
///
/// A bridge with real hardware behind it is not among the ones left out: a
/// bridge holding the computer's own address with a physical port attached
/// to it connects to the outside network, and the phones on it need the
/// rule.
fn arrives_from_outside(name: &str) -> bool {
    if name == "lo" {
        return false;
    }
    let path = format!("/sys/class/net/{name}");
    let sysfs = Path::new(&path);
    if !sysfs.join("bridge").is_dir() {
        return true;
    }
    bridge_reaches_outside(sysfs)
}

/// Whether the bridge at `sysfs` — `/sys/class/net/<name>/`, which holds a
/// `bridge/` entry — reaches the outside network: a port backed by real
/// hardware has a `device` entry, a virtual port — a container's `veth`, a
/// VM's `tap` — has none. A bridge with no readable ports reaches nothing.
fn bridge_reaches_outside(sysfs: &Path) -> bool {
    let Ok(ports) = fs::read_dir(sysfs.join("brif")) else {
        return false;
    };
    ports
        .filter_map(Result::ok)
        .any(|port| port.path().join("device").exists())
}

/// Every interface outside traffic can arrive on: a daemon listening on all
/// interfaces is served by all of them, and a phone's network reaches it on
/// whichever of them has a route in, so every one of their zones needs the
/// rule. The loopback and the bridges joining only the computer's own
/// machines are not among them.
fn every_interface() -> Vec<String> {
    interface_names(|interface| arrives_from_outside(&interface.name))
}

/// The interfaces holding `address`, so a bound address can be traced to
/// the zones firewalld gives them.
fn interfaces_holding(address: IpAddr) -> Vec<String> {
    interface_names(move |interface| interface.ip() == address)
}

/// Opens or closes `port/tcp` in both of firewalld's configurations: the
/// permanent, so the rule survives a restart, and then the runtime, so
/// phones reach the port at once.
///
/// The permanent half goes first on purpose, because a change that fails
/// part way should leave the port closed rather than open. Were the runtime
/// first, a permanent half that failed — an approval the person did not give,
/// a run that gave up — would leave the port open with no record naming it,
/// and turning remote control off would then plan nothing and never offer to
/// close it. An open whose runtime half fails after its permanent half landed
/// would otherwise leave the port standing only in the permanent
/// configuration, for a later turn-off to forget and a reload to open; its
/// permanent half is undone there — whether the runtime half answered with a
/// failure or gave up entirely with an error — but only the half this attempt
/// raised, so a failed open neither leaves a rule behind nor erases one that
/// already stood. An undo that itself fails is named in the error rather than
/// left silent, since the port would still stand in the permanent config.
///
/// Returns the halves this attempt added, so an open across several zones
/// undoes only what it added when a later zone fails — a half already
/// standing is not undone.
fn change_port(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    zone: Option<&str>,
    port: u16,
    open: bool,
) -> Result<Raised> {
    let mut rule = OsString::from(if open {
        "--add-port="
    } else {
        "--remove-port="
    });
    rule.push(format!("{port}/tcp"));
    // Without `--zone` firewalld asks for its default zone, which is what a
    // rule with no zone to name wants.
    let zone_flag = zone.map(|zone| {
        let mut flag = OsString::from("--zone=");
        flag.push(zone);
        flag
    });
    // What this attempt added, half by half: only what it added may be
    // undone, so a failed open never erases a rule that already stood — a
    // manual one, or one an older run left without a record.
    let mut added = Raised {
        permanent: false,
        runtime: false,
    };
    for permanent in [true, false] {
        let mut args: Vec<&OsStr> = Vec::with_capacity(3);
        if let Some(flag) = zone_flag.as_ref() {
            args.push(flag.as_os_str());
        }
        if permanent {
            args.push(OsStr::new("--permanent"));
        }
        args.push(rule.as_os_str());
        let outcome = run(&args);
        if permanent && open {
            // A permanent add landing with exit 0 raised the rule itself;
            // ALREADY_ENABLED means it already stood, and is not undone.
            added.permanent = matches!(&outcome, Ok(out) if out.code == Some(0));
        }
        if !permanent && open {
            // The same for the runtime half: ALREADY_ENABLED means the rule
            // stood there before this attempt, and is not undone.
            added.runtime = matches!(&outcome, Ok(out) if out.code == Some(0));
        }
        // A run that answered with no exit — a deadline given up, a process
        // that would not run — did not land its half with a known answer.
        let done = match &outcome {
            Ok(out) => match out.code {
                Some(0) => true,
                Some(ALREADY_ENABLED) => open,
                Some(NOT_ENABLED) => !open,
                _ => false,
            },
            Err(_) => false,
        };
        if !done {
            // A permanent add that gave up at the deadline may still be
            // landing: firewalld finishes a request even when the client
            // that sent it is killed before the reply comes back, so the
            // rule may stand in the zone with nothing tracking it. The
            // error says so, and the caller records the zone under no
            // bind, so the plan raises the rule again and a later close
            // takes it down however the add landed.
            if open
                && permanent
                && matches!(
                    &outcome,
                    Err(Error::Process(firewall::Error::Timeout { .. }))
                )
            {
                let cause = match outcome {
                    Err(source) => source,
                    Ok(out) => Error::Failed {
                        program: FIREWALL_CMD,
                        message: message(&out),
                    },
                };
                return Err(Error::Unknown {
                    port,
                    zone: zone.map(str::to_owned),
                    cause: Box::new(cause),
                });
            }
            // An open whose runtime half failed after its permanent half
            // landed would leave the port standing only in the permanent
            // configuration: a later turn-off removes the record without
            // touching it, and the next reload opens a port nothing tracks.
            // Undo the permanent rule this attempt raised, so a failed open
            // leaves nothing behind; a rule that already stood is left alone.
            let mut undo_failed: Option<String> = None;
            if open && !permanent && added.permanent {
                let mut undo = OsString::from("--remove-port=");
                undo.push(format!("{port}/tcp"));
                let mut undo_args: Vec<&OsStr> = Vec::with_capacity(3);
                if let Some(flag) = zone_flag.as_ref() {
                    undo_args.push(flag.as_os_str());
                }
                undo_args.push(OsStr::new("--permanent"));
                undo_args.push(undo.as_os_str());
                // Best effort, but not silently: if the undo itself fails the
                // port still stands in the permanent configuration, and the
                // error the caller reports names that rather than leaving it
                // stranded for a reload to open. The undo's own answer counts
                // too: taking the rule down lands on exit 0, or on
                // NOT_ENABLED when there was none to remove; any other exit,
                // or a run that gave up, is a failure to surface.
                undo_failed = match run(&undo_args) {
                    Err(source) => Some(source.to_string()),
                    Ok(out) => match out.code {
                        Some(0) | Some(NOT_ENABLED) => None,
                        _ => Some(message(&out)),
                    },
                };
            }
            let failure = match outcome {
                Ok(out) => Error::Failed {
                    program: FIREWALL_CMD,
                    message: message(&out),
                },
                Err(source) => source,
            };
            return Err(match undo_failed {
                None => failure,
                Some(undo_message) => Error::Stranded {
                    port,
                    undo: undo_message,
                    cause: Box::new(failure),
                },
            });
        }
    }
    Ok(added)
}

/// A failed run's message: what it printed, bounded, or its exit.
fn message(run: &Run) -> String {
    let text = run.text.trim();
    if text.is_empty() {
        return match run.code {
            Some(code) => format!("exited with code {code}"),
            None => "was stopped".to_owned(),
        };
    }
    text.chars().take(MESSAGE_LIMIT).collect()
}

/// Whether firewalld runs, as systemd says: `systemctl is-active --quiet
/// firewalld`. Unprivileged, and it reads systemd rather than firewalld, so
/// it raises no dialog of its own however firewalld guards its own methods.
#[cfg(target_os = "linux")]
fn state() -> Result<Run> {
    ask(
        SYSTEMCTL,
        &[
            OsStr::new("is-active"),
            OsStr::new("--quiet"),
            OsStr::new("firewalld"),
        ],
    )
}

/// Runs one `firewall-cmd` change. Every call from here changes the
/// firewall, so each goes through `pkexec`, whose dialog the person answers.
#[cfg(target_os = "linux")]
fn run(args: &[&OsStr]) -> Result<Run> {
    let all = std::iter::once(OsStr::new(FIREWALL_CMD))
        .chain(args.iter().copied())
        .collect::<Vec<_>>();
    ask(PKEXEC, &all)
}

/// `program` with `args`, as one [`Run`]. Gives up after [`DEADLINE`].
#[cfg(target_os = "linux")]
fn ask(program: &'static str, args: &[&OsStr]) -> Result<Run> {
    let (status, text) = firewall::output(program, args.iter().copied(), DEADLINE)?;
    Ok(Run {
        code: status.code(),
        text,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
