//! Local policy never enters the fleet record. The forwarder supplies its cwd,
//! not a UI workspace ID. Two spaces with the same folder share a rule.
use super::{Error, Record, Result, Settings};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub folders: BTreeMap<String, bool>,
    pub future: bool,
    pub separate: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            folders: BTreeMap::new(),
            future: true,
            separate: false,
        }
    }
}

pub fn digest(value: &impl Serialize) -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(value)?)))
}
pub fn folder_id(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err(Error::Invalid);
    }
    digest(&path.canonicalize()?)
}
impl Policy {
    pub(super) fn compact(&mut self) {
        self.folders.retain(|_, enabled| *enabled != self.future);
    }
    pub fn permits(&self, id: &str) -> bool {
        self.folders.get(id).copied().unwrap_or(self.future)
    }
    pub fn restricts(&self, old: &Self) -> bool {
        (!self.future || old.future)
            && (!old.separate || self.separate)
            && self
                .folders
                .keys()
                .chain(old.folders.keys())
                .all(|k| !self.permits(k) || old.permits(k))
    }
}
impl Settings {
    pub fn revision(&self, r: &Record) -> Result<String> {
        digest(&(
            r,
            self.trusted(r),
            self.sign_outs.get(&r.id),
            self.policies.get(&r.id),
            &self.fleet,
            self.sync,
        ))
    }
    pub fn policy(&self, r: &Record) -> Policy {
        self.policies.get(&r.id).cloned().unwrap_or_default()
    }
    pub(super) fn visible(&self, r: &Record, agent: &str, folder: Option<&str>) -> bool {
        self.trusted(r)
            && r.server.allows(agent)
            && self.policies.get(&r.id).is_none_or(|p| {
                (p.future && p.folders.is_empty()) || folder.is_some_and(|k| p.permits(k))
            })
    }
    pub(super) fn partition(&self, r: &Record, agent: &str) -> String {
        if self.policies.get(&r.id).is_some_and(|p| p.separate) {
            agent.to_owned()
        } else {
            String::new()
        }
    }
}
