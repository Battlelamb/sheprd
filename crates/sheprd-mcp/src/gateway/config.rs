//! The gateway owns its settings file. Fleet updates never edit unrelated preferences.
use super::{Error, Result};
use crate::client::validate_api_url;
use serde::{Deserialize, Serialize};
use sheprd_client::{local_path, settings_files};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::PathBuf,
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    #[default]
    None,
    Oauth,
    Bearer,
    Header,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    pub name: String,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub secret_env: Vec<String>,
    pub workspace: bool,
    pub auth: Auth,
    pub header: Option<String>,
    pub client_id: Option<String>,
    pub enabled: bool,
    pub agents: BTreeSet<String>,
    pub tools: BTreeSet<String>,
}
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
// Tool names can include dots and be longer than local identifiers.
fn valid_tool_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
impl Server {
    pub fn validate(&self) -> Result<()> {
        if !valid_name(&self.name)
            || self.name.contains("__")
            || self.name.ends_with('_')
            || self.agents.iter().any(|s| !valid_name(s))
            || self.tools.iter().any(|s| !valid_tool_name(s))
        {
            return Err(Error::Invalid);
        }
        match (&self.url, &self.command) {
            (Some(url), None) => {
                validate_api_url(url)?;
                if !self.args.is_empty()
                    || !self.env.is_empty()
                    || !self.secret_env.is_empty()
                    || self.workspace
                {
                    return Err(Error::Invalid);
                }
                match (self.auth, self.header.as_deref()) {
                    (Auth::Header, Some(name))
                        if valid_name(name) && name.to_ascii_lowercase().starts_with("x-") => {}
                    (Auth::Header, _) | (_, Some(_)) => return Err(Error::Invalid),
                    _ => {}
                }
            }
            (None, Some(cmd))
                if !cmd.trim().is_empty()
                    && self.auth == Auth::None
                    && self.header.is_none()
                    && self.client_id.is_none() =>
            {
                if self
                    .env
                    .keys()
                    .chain(&self.secret_env)
                    .any(|name| !valid_name(name))
                    || self
                        .secret_env
                        .iter()
                        .any(|name| self.env.contains_key(name))
                {
                    return Err(Error::Invalid);
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(())
    }
    // Keep imported and legacy records readable for editing and removal.
    // Only the receiving machine can validate its native path syntax.
    pub(super) fn check_command(&self) -> Result<()> {
        if !self.secret_env.is_empty()
            && !self
                .command
                .as_deref()
                .is_some_and(|cmd| std::path::Path::new(cmd).is_absolute())
        {
            return Err(Error::SecretCommand);
        }
        Ok(())
    }
    pub fn allows(&self, agent: &str) -> bool {
        self.enabled && (self.agents.is_empty() || self.agents.contains(agent))
    }
    pub(super) fn permits(&self, name: &str) -> bool {
        valid_tool_name(name) && (self.tools.is_empty() || self.tools.contains(name))
    }
    pub fn requires_secret(&self) -> bool {
        self.auth != Auth::None || !self.secret_env.is_empty()
    }
    pub fn binding(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        let bytes = serde_json::to_vec(&(
            &self.url,
            &self.command,
            &self.args,
            &self.env,
            &self.secret_env,
            self.workspace,
            self.auth,
            &self.header,
            &self.client_id,
        ))?;
        use base64::Engine as _;
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes)))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: Uuid,
    pub server: Server,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub writer: String,
    #[serde(default)]
    pub home: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub shared: bool,
}
impl Record {
    pub fn new(server: Server) -> Self {
        Self {
            id: Uuid::new_v4(),
            server,
            version: 1,
            writer: String::new(),
            home: String::new(),
            deleted: false,
            shared: false,
        }
    }
    pub fn key(&self) -> Result<String> {
        Ok(format!("{}-{}", self.id, self.server.binding()?))
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub servers: Vec<Record>,
    // Local approval binds to the record and its exact execution target.
    pub approved: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub policies: BTreeMap<Uuid, super::Policy>,
    // Local only. A sign-out invalidates every outstanding browser callback.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sign_outs: BTreeMap<Uuid, Uuid>,
    // Unapproved imports remain untrusted when detached from an old fleet.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub unapproved_local: BTreeSet<Uuid>,
    pub allow_plaintext: bool,
    pub sync: bool,
    pub member: String,
    pub fleet: String,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    mcp: Settings,
}
impl File {
    fn encode(&self) -> Result<String> {
        self.mcp.validate()?;
        let text = toml::to_string_pretty(self)?;
        if text.len() > 1_048_576 {
            return Err(Error::Limit);
        }
        Ok(text)
    }
}
impl Settings {
    pub(super) fn encode(self) -> Result<String> {
        File { mcp: self }.encode()
    }

    pub fn active(&self) -> impl Iterator<Item = &Record> {
        self.servers.iter().filter(|r| !r.deleted)
    }
    pub fn trusted(&self, r: &Record) -> bool {
        if r.shared {
            r.key().is_ok_and(|key| self.approved.contains(&key))
        } else {
            !self.unapproved_local.contains(&r.id)
        }
    }
    pub fn validate(&self) -> Result<()> {
        if self.policies.len() > 32
            || self.policies.values().any(|p| p.folders.len() > 512)
            || self.servers.len() > 256
            || self.active().count() > 32
        {
            return Err(Error::Limit);
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for r in &self.servers {
            r.server.validate()?;
            if !ids.insert(r.id) || (!r.deleted && !names.insert(&r.server.name)) {
                return Err(Error::Changed);
            }
        }
        Ok(())
    }
    pub fn find(&self, name: &str) -> Result<&Record> {
        self.active()
            .find(|r| r.server.name == name)
            .ok_or(Error::Changed)
    }
    pub fn put(&mut self, previous: Option<&Record>, mut next: Record) -> Result<()> {
        next.server.validate()?;
        if !next.deleted && next.server.enabled {
            next.server.check_command()?;
        }
        if next.shared {
            // While paused, allow an existing shared server to be disabled
            // or removed. Preserve its identity for the next exchange.
            let reducing = previous.is_some_and(|old| {
                let mut expected = old.clone();
                expected.deleted = next.deleted;
                expected.server.enabled = next.server.enabled;
                old.shared
                    && !old.deleted
                    && expected == next
                    && (next.deleted || (old.server.enabled && !next.server.enabled))
            });
            if self.member.is_empty() || (!self.sync && !reducing) {
                return Err(Error::Invalid);
            }
            // Approval is local. Publishing a new version for it could
            // overwrite a concurrent edit or deletion on another computer.
            if previous == Some(&next) && !next.deleted {
                if !self.servers.contains(&next) {
                    return Err(Error::Changed);
                }
                self.approved.insert(next.key()?);
                return Ok(());
            }
            next.writer.clone_from(&self.member);
            if next.home.is_empty() {
                next.home.clone_from(&self.member);
            }
        }
        let approve = self.sync || previous.is_some_and(|r| self.trusted(r));
        if let Some(old) = previous {
            if old.id != next.id {
                return Err(Error::Changed);
            }
            next.version = old.version.checked_add(1).ok_or(Error::Limit)?;
            self.approved.remove(&old.key()?);
            let slot = self
                .servers
                .iter_mut()
                .find(|r| *r == old)
                .ok_or(Error::Changed)?;
            *slot = next.clone();
            self.unapproved_local.remove(&old.id);
        } else {
            self.servers.push(next.clone());
        }
        if next.shared && !next.deleted && approve {
            self.approved.insert(next.key()?);
        }
        self.servers.retain(|r| !r.deleted || r.shared);
        self.validate()
    }
}
#[derive(Clone)]
pub struct Config {
    pub(super) broker: Option<std::sync::Arc<dyn super::Broker>>,
    pub(super) directory: PathBuf,
}
impl Config {
    pub fn local() -> Result<Self> {
        Ok(Self::at(local_path::config_dir()?))
    }
    pub fn at(directory: PathBuf) -> Self {
        Self {
            directory,
            broker: None,
        }
    }
    pub fn path(&self) -> PathBuf {
        self.directory.join("mcp.toml")
    }
    pub(super) fn lock(&self, name: &str) -> Result<fs::File> {
        sheprd_client::config_migration::create_config_dir(&self.directory)?;
        let file = settings_files::open_lock(&self.directory.join(name))?;
        file.lock()?;
        Ok(file)
    }
    pub fn read(&self) -> Result<Settings> {
        let mut text = String::new();
        match fs::File::open(self.path()) {
            Ok(file) => {
                file.take(1_048_577).read_to_string(&mut text)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) => return Err(e.into()),
        }
        if text.len() > 1_048_576 {
            return Err(Error::Limit);
        }
        let file: File = toml::from_str(&text)?;
        file.mcp.validate()?;
        Ok(file.mcp)
    }
    pub fn edit<T>(&self, change: impl FnOnce(&mut Settings) -> Result<T>) -> Result<T> {
        let _lock = self.lock("mcp.lock")?;
        self.edit_locked(change)
    }
    pub(super) fn edit_locked<T>(
        &self,
        change: impl FnOnce(&mut Settings) -> Result<T>,
    ) -> Result<T> {
        let mut mcp = self.read()?;
        let before = mcp.clone();
        let result = change(&mut mcp)?;
        if before != mcp {
            mcp.policies
                .retain(|id, _| mcp.servers.iter().any(|r| !r.deleted && r.id == *id));
            mcp.sign_outs
                .retain(|id, _| mcp.servers.iter().any(|r| !r.deleted && r.id == *id));
            let file = File { mcp };
            let text = file.encode()?;
            self.purge_changed(&before, &file.mcp)?;
            settings_files::replace(&self.path(), &text)?;
        }
        Ok(result)
    }
}
