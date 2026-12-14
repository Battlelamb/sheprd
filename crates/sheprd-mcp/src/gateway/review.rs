//! The daemon keeps short-lived, immutable proposals in memory. Only the
//! private desktop socket can claim one. Phones get status and an opaque ID.
use super::{Config, Error, Policy, Record, Result, Server, Settings};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Review {
    pub id: Uuid,
    pub change: Change,
    folders: BTreeMap<String, String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub enum Change {
    Add {
        servers: Vec<Server>,
        policy: Policy,
    },
    Sync {
        enabled: bool,
        revision: String,
    },
    Update {
        revision: String,
        record: Box<Record>,
        action: Action,
    },
}
#[derive(Clone, Serialize, Deserialize)]
pub enum Action {
    Approve,
    Share,
    Login,
    Access {
        agents: BTreeSet<String>,
        tools: BTreeSet<String>,
        policy: Policy,
    },
}
impl Change {
    pub fn sync_revision(s: &Settings) -> Result<String> {
        super::digest(&(s.sync, &s.member, &s.fleet))
    }
    /// Validate under the same lock used to publish the new configuration.
    /// The caller must have obtained local consent for any expansion.
    pub fn apply(&self, s: &mut Settings) -> Result<Option<Record>> {
        match self {
            Self::Add { servers, policy } => {
                for server in servers {
                    let r = Record::new(server.clone());
                    set_policy(s, r.id, policy);
                    s.put(None, r)?;
                }
            }
            Self::Sync { enabled, revision } => {
                if *revision != Self::sync_revision(s)? {
                    return Err(Error::Changed);
                }
                s.sync = *enabled;
            }
            Self::Update {
                revision,
                record,
                action,
            } => {
                if s.find(&record.server.name)? != record.as_ref()
                    || s.revision(record)? != *revision
                {
                    return Err(Error::Changed);
                }
                if !s.trusted(record) && !matches!(action, Action::Approve) {
                    return Err(Error::Invalid);
                }
                let mut next = record.as_ref().clone();
                match action {
                    Action::Approve => {}
                    Action::Share => next.shared = true,
                    Action::Login => return Ok(Some(next)),
                    Action::Access {
                        agents,
                        tools,
                        policy,
                    } => {
                        next.server.agents.clone_from(agents);
                        next.server.tools.clone_from(tools);
                        set_policy(s, record.id, policy);
                        if next == **record {
                            return Ok(None);
                        }
                    }
                }
                s.put(Some(record), next)?;
            }
        }
        Ok(None)
    }
}
fn set_policy(s: &mut Settings, id: Uuid, policy: &Policy) {
    let mut policy = policy.clone();
    policy.compact();
    if policy == Policy::default() {
        s.policies.remove(&id);
    } else {
        s.policies.insert(id, policy);
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Pending,
    Working,
    Browser,
    Completed,
    Declined,
    Failed,
    Cancelled,
}
#[derive(Serialize, Deserialize)]
pub enum Decision {
    Next,
    Claim(Uuid),
    Decline(Uuid),
    Report(Uuid, Stage),
}
struct Entry {
    owner: String,
    at: Instant,
    stage: Stage,
    review: Review,
}
static QUEUE: Mutex<BTreeMap<Uuid, Entry>> = Mutex::new(BTreeMap::new());
fn queue() -> Result<std::sync::MutexGuard<'static, BTreeMap<Uuid, Entry>>> {
    let mut q = QUEUE.lock().map_err(|_| Error::Remote)?;
    q.retain(|_, v| v.at.elapsed() < Duration::from_secs(600));
    Ok(q)
}
pub fn submit(
    owner: String,
    mut change: Change,
    mut folders: BTreeMap<String, String>,
) -> Result<Uuid> {
    // Only show explicit exceptions. With a large workspace list, including
    // every inherited rule can obscure the actual permission change.
    if let Change::Add { policy, .. }
    | Change::Update {
        action: Action::Access { policy, .. },
        ..
    } = &mut change
    {
        policy.compact();
        folders.retain(|id, _| policy.folders.contains_key(id));
    } else {
        folders.clear();
    }
    if serde_json::to_vec(&(&change, &folders))?.len() > 65536 {
        return Err(Error::Limit);
    }
    let mut q = queue()?;
    if q.values().any(|v| {
        v.owner == owner && matches!(v.stage, Stage::Pending | Stage::Working | Stage::Browser)
    }) {
        return Err(Error::Changed);
    }
    if q.len() >= 32 {
        let stale = q
            .iter()
            .filter(|(_, v)| !matches!(v.stage, Stage::Pending | Stage::Working | Stage::Browser))
            .min_by_key(|(_, v)| v.at)
            .map(|(k, _)| *k)
            .ok_or(Error::Limit)?;
        q.remove(&stale);
    }
    let id = Uuid::new_v4();
    q.insert(
        id,
        Entry {
            owner,
            at: Instant::now(),
            stage: Stage::Pending,
            review: Review {
                id,
                change,
                folders,
            },
        },
    );
    Ok(id)
}
pub fn active(owner: &str) -> Result<Option<(Uuid, Stage)>> {
    Ok(queue()?
        .values()
        .find(|e| {
            e.owner == owner && matches!(e.stage, Stage::Pending | Stage::Working | Stage::Browser)
        })
        .map(|e| (e.review.id, e.stage)))
}
pub fn status(owner: &str, id: Uuid, cancel: bool) -> Result<Stage> {
    let mut q = queue()?;
    let entry = q
        .get_mut(&id)
        .filter(|e| e.owner == owner)
        .ok_or(Error::Changed)?;
    if cancel && entry.stage == Stage::Pending {
        entry.stage = Stage::Cancelled;
    }
    Ok(entry.stage)
}
pub(super) fn decide(decision: Decision) -> Result<Option<Review>> {
    let mut q = queue()?;
    let (id, next) = match decision {
        Decision::Next => {
            return Ok(q
                .values()
                .filter(|e| e.stage == Stage::Pending)
                .min_by_key(|e| e.at)
                .map(|e| e.review.clone()));
        }
        Decision::Claim(id) => (id, Stage::Working),
        Decision::Decline(id) => (id, Stage::Declined),
        Decision::Report(id, stage)
            if matches!(stage, Stage::Completed | Stage::Failed | Stage::Browser) =>
        {
            (id, stage)
        }
        _ => return Err(Error::Invalid),
    };
    let entry = q.get_mut(&id).ok_or(Error::Changed)?;
    if !matches!(
        (entry.stage, next),
        (Stage::Pending, Stage::Working | Stage::Declined)
            | (
                Stage::Working | Stage::Browser,
                Stage::Completed | Stage::Failed | Stage::Browser
            )
    ) {
        return Err(Error::Changed);
    }
    entry.stage = next;
    Ok(Some(entry.review.clone()))
}
pub fn pending(c: &Config) -> Result<Option<Review>> {
    super::endpoint::review(c, Decision::Next)
}
impl Review {
    /// Only the local settings window gets this, including the exact target.
    pub fn description(&self) -> String {
        let mut value = serde_json::to_value(&self.change).unwrap_or_default();
        if let Some(update) = value.get_mut("Update").and_then(|v| v.as_object_mut()) {
            update.remove("revision");
        }
        if let Some(sync) = value.get_mut("Sync").and_then(|v| v.as_object_mut()) {
            sync.remove("revision");
        }
        for key in ["Add", "Update"] {
            let Some(section) = value.get_mut(key) else {
                continue;
            };
            let policy = if key == "Add" {
                section.get_mut("policy")
            } else {
                section.pointer_mut("/action/Access/policy")
            };
            if let Some(folders) = policy
                .and_then(|p| p.get_mut("folders"))
                .and_then(|v| v.as_object_mut())
            {
                for (id, name) in &self.folders {
                    if let Some(rule) = folders.remove(id) {
                        folders.insert(format!("{name} ({id})"), rule);
                    }
                }
            }
        }
        serde_json::to_string_pretty(&value)
            .unwrap_or_default()
            .chars()
            .flat_map(|c| {
                if c == '\n' || c.is_ascii_graphic() || c == ' ' {
                    c.to_string()
                } else {
                    c.escape_unicode().to_string()
                }
                .chars()
                .collect::<Vec<_>>()
            })
            .collect()
    }
    pub fn accept(&self, c: &Config) -> Result<Option<Record>> {
        super::endpoint::review(c, Decision::Claim(self.id))?.ok_or(Error::Changed)?;
        let outcome = c.edit(|s| self.change.apply(s));
        match &outcome {
            Ok(None) => self.report(c, Stage::Completed),
            Ok(Some(_)) => {}
            Err(_) => self.report(c, Stage::Failed),
        }
        outcome
    }
    pub fn decline(&self, c: &Config) -> Result<()> {
        super::endpoint::review(c, Decision::Decline(self.id)).map(|_| ())
    }
    pub fn report(&self, c: &Config, stage: Stage) {
        let _ = super::endpoint::review(c, Decision::Report(self.id, stage));
    }
}
