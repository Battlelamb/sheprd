//! The process-wide session pool. Never hold the pool lock over network I/O.
use super::{Config, Error, Record, Result, upstream::Upstream};
use crate::{Call, Handler, Tool, ToolResult, UnknownTool};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Host {
    pub(super) config: Config,
    pub(super) discovery: Arc<super::discovery::Discovery>,
    pool: Arc<Mutex<Vec<Slot>>>,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Access {
    pub agent: String,
    pub folder: Option<String>,
    pub partition: String,
}
impl Access {
    fn matches(&self, settings: &super::Settings, r: &Record) -> bool {
        self.agent.is_empty()
            || (settings.visible(r, &self.agent, self.folder.as_deref())
                && settings.partition(r, &self.agent) == self.partition)
    }
}
struct Slot {
    partition: String,
    record: Record,
    cwd: PathBuf,
    folder: Option<String>,
    touched: Instant,
    session: Arc<Mutex<Option<Upstream>>>,
}
impl Slot {
    // The pool lock prevents acquiring another reference between the
    // count check and eviction. Never discard a slot with a waiting caller.
    fn evictable(&self, settings: &super::Settings) -> bool {
        if Arc::strong_count(&self.session) > 1 {
            return false;
        }
        let separate = settings
            .policies
            .get(&self.record.id)
            .is_some_and(|p| p.separate);
        self.touched.elapsed() >= Duration::from_secs(600)
            || settings.find(&self.record.server.name).ok() != Some(&self.record)
            || !self.record.server.enabled
            || !settings.trusted(&self.record)
            || separate == self.partition.is_empty()
            || self
                .session
                .try_lock()
                .is_ok_and(|guard| guard.as_ref().is_none_or(Upstream::stopped))
    }
}
impl Host {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            pool: Arc::default(),
            discovery: Arc::default(),
        }
    }
    pub(super) fn probe(&self, name: &str, key: &str) -> Result<usize> {
        let settings = self.config.read()?;
        let record = settings.find(name)?;
        if record.key()? != key || !settings.trusted(record) || !record.server.enabled {
            return Err(Error::Changed);
        }
        let cwd = sheprd_client::local_path::home_dir().ok_or(Error::Invalid)?;
        self.with(record, cwd, |up| Ok(up.tools.len()))
    }
    /// Discard idle upstream connections only. Never tear down a running
    /// tool call or its waiting callers on behalf of another client.
    pub(super) fn reconnect(&self, name: &str, revision: &str) -> Result<usize> {
        let settings = self.config.read()?;
        let r = settings.find(name)?;
        if !settings.trusted(r) || !r.server.enabled || settings.revision(r)? != revision {
            return Err(Error::Changed);
        }
        let idle: Vec<_> = {
            let mut pool = self.pool.lock().map_err(|_| Error::Remote)?;
            if pool
                .iter()
                .any(|s| s.record.id == r.id && Arc::strong_count(&s.session) > 1)
            {
                return Err(Error::Changed);
            }
            pool.extract_if(.., |s| s.record.id == r.id).collect()
        };
        drop(idle);
        let cwd = sheprd_client::local_path::home_dir().ok_or(Error::Invalid)?;
        self.with(r, cwd, |up| Ok(up.tools.len()))
    }

    pub(super) fn recent(&self) -> Result<super::Connections> {
        let settings = self.config.read()?;
        let mut active = super::Connections {
            management: true,
            ..Default::default()
        };
        if settings.sync
            && let Some(broker) = &self.config.broker
        {
            active.peers = broker.recent(&settings.fleet);
        }
        let pool = self.pool.lock().map_err(|_| Error::Remote)?;
        let mut remaining = 1024usize;
        for slot in pool.iter() {
            if settings.find(&slot.record.server.name).ok() == Some(&slot.record)
                && settings.trusted(&slot.record)
                && let Ok(guard) = slot.session.try_lock()
                && let Some(upstream) = guard.as_ref()
                && !upstream.stopped()
                && !upstream.stale()
            {
                let partition = settings.partition(&slot.record, &slot.partition);
                if partition != slot.partition
                    || (partition.is_empty() && settings.policy(&slot.record).separate)
                {
                    continue;
                }
                let folder = if slot.record.server.workspace {
                    slot.folder.clone()
                } else {
                    None
                };
                if slot.record.server.workspace
                    && folder
                        .as_deref()
                        .is_none_or(|key| !settings.policy(&slot.record).permits(key))
                {
                    continue;
                }
                let count = remaining.min(256).min(upstream.tools.len());
                remaining -= count;
                active.inventory.push(super::Inventory {
                    revision: settings.revision(&slot.record)?,
                    folder,
                    agent: partition,
                    tools: upstream
                        .tools
                        .iter()
                        .take(count)
                        .map(|t| t.name.clone())
                        .collect(),
                    partial: upstream.tools.len() > count,
                });
                active
                    .local
                    .insert(slot.record.server.name.clone(), upstream.tools.len());
            }
        }
        Ok(active)
    }
    #[cfg(all(test, unix))]
    pub(super) fn session_count(&self) -> Result<usize> {
        Ok(self.pool.lock().map_err(|_| Error::Remote)?.len())
    }

    pub(super) fn prune(&self) {
        let settings = self.config.read().unwrap_or_default();
        let Ok(mut pool) = self.pool.lock() else {
            return;
        };
        let expired: Vec<_> = pool.extract_if(.., |s| s.evictable(&settings)).collect();
        drop(pool);
        drop(expired);
    }
    pub fn handler(&self, agent: String, cwd: PathBuf) -> impl Handler + use<> {
        Gateway {
            host: self.clone(),
            revision: Arc::default(),
            watches: Vec::new(),
            agent,
            cwd,
        }
    }
    pub(super) fn with<T>(
        &self,
        r: &Record,
        cwd: PathBuf,
        action: impl FnOnce(&mut Upstream) -> Result<T>,
    ) -> Result<T> {
        self.with_access(r, cwd, &Access::default(), action)
    }
    pub(super) fn with_access<T>(
        &self,
        r: &Record,
        cwd: PathBuf,
        access: &Access,
        action: impl FnOnce(&mut Upstream) -> Result<T>,
    ) -> Result<T> {
        let result = self.use_session(r, cwd, access, action);
        if r.shared
            && let Some(broker) = &self.config.broker
            && let Ok(key) = r.key()
        {
            broker.observed(key, result.is_ok());
        }
        result
    }
    fn use_session<T>(
        &self,
        r: &Record,
        cwd: PathBuf,
        access: &Access,
        action: impl FnOnce(&mut Upstream) -> Result<T>,
    ) -> Result<T> {
        let folder = if r.server.workspace {
            Some(super::folder_id(&cwd)?)
        } else {
            None
        };
        if r.server.workspace && !access.agent.is_empty() && folder != access.folder {
            return Err(Error::Changed);
        }
        // Reap obsolete partitions across the entire pool before checking
        // capacity. Drop their subprocesses after releasing the pool lock.
        let settings = self.config.read()?;
        let expired: Vec<_>;
        let session = {
            let mut pool = self.pool.lock().map_err(|_| Error::Remote)?;
            expired = pool.extract_if(.., |s| s.evictable(&settings)).collect();
            if let Some(slot) = pool.iter_mut().find(|s| {
                s.record == *r
                    && s.cwd == cwd
                    && s.folder == folder
                    && s.partition == access.partition
            }) {
                slot.touched = Instant::now();
                slot.session.clone()
            } else {
                if pool.len() >= 64 {
                    return Err(Error::Limit);
                }
                let session = Arc::default();
                pool.push(Slot {
                    folder,
                    partition: access.partition.clone(),
                    record: r.clone(),
                    cwd: cwd.clone(),
                    touched: Instant::now(),
                    session: Arc::clone(&session),
                });
                session
            }
        };
        drop(expired);
        let mut guard = session.lock().map_err(|_| Error::Remote)?;
        let current = self.config.read()?;
        if !access.matches(&current, r)
            || current.find(&r.server.name)? != r
            || !current.trusted(r)
            || !r.server.enabled
        {
            return Err(Error::Changed);
        }
        if let Some(existing) = guard.as_mut() {
            let fresh = match self.config.credential(r, None) {
                Ok(fresh) => fresh,
                Err(error) => {
                    *guard = None;
                    return Err(error);
                }
            };
            if existing.stopped()
                || matches!((&fresh,&existing.credential),(Some(a),Some(b)) if a.bearer().expose_secret()!=b.bearer().expose_secret())
            {
                *guard = None;
            }
        }
        if let Some(up) = guard.as_mut() {
            if up.refresh_due(Instant::now())
                && let Err(error) = up.refresh(&self.config, r)
            {
                *guard = None;
                return Err(error);
            }
        } else {
            *guard = Some(Upstream::connect(&self.config, r, &cwd)?);
        }
        let current = self.config.read()?;
        if current.find(&r.server.name)? != r || !current.trusted(r) || !access.matches(&current, r)
        {
            return Err(Error::Changed);
        }
        let result = action(guard.as_mut().ok_or(Error::Remote)?);
        if result.is_err() {
            *guard = None;
        }
        result
    }
}
struct Gateway {
    revision: Arc<AtomicU64>,
    watches: Vec<super::discovery::Watch>,
    host: Host,
    agent: String,
    cwd: PathBuf,
}
impl Gateway {
    fn access(&self, settings: &super::Settings, r: &Record, folder: Option<String>) -> Access {
        Access {
            agent: self.agent.clone(),
            folder,
            partition: settings.partition(r, &self.agent),
        }
    }
    fn directory(&self, r: &Record) -> PathBuf {
        if r.server.workspace {
            self.cwd.clone()
        } else {
            sheprd_client::local_path::home_dir()
                .unwrap_or_else(|| self.host.config.directory.clone())
        }
    }
    fn invoke(&self, call: Call) -> Result<Value> {
        let (server, tool) = call.name.split_once("__").ok_or(Error::Invalid)?;
        let settings = self.host.config.read()?;
        let r = settings.find(server)?;
        let folder = super::folder_id(&self.cwd).ok();
        if !settings.visible(r, &self.agent, folder.as_deref()) || !r.server.permits(tool) {
            return Err(Error::Invalid);
        }
        self.host.with_access(
            r,
            self.directory(r),
            &self.access(&settings, r, folder),
            |up| {
                if !up.tools.iter().any(|t| t.name == call.name) {
                    return Err(Error::Invalid);
                }
                let result = up.request(
                    &self.host.config,
                    r,
                    "tools/call",
                    json!({"name":tool,"arguments":call.arguments}),
                )?;
                if !result["content"].is_array() {
                    return Err(Error::Remote);
                }
                Ok(result)
            },
        )
    }
}
impl Handler for Gateway {
    fn tools_revision(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let mut hash = std::hash::DefaultHasher::new();
        for path in [
            self.host.config.path(),
            self.host.config.directory.join("mcp-revision"),
        ] {
            if let Ok(meta) = std::fs::metadata(path) {
                meta.len().hash(&mut hash);
                meta.modified().ok().hash(&mut hash);
            }
        }
        for watch in &self.watches {
            if watch.changed() {
                self.revision.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.revision.load(Ordering::Relaxed).hash(&mut hash);
        Some(hash.finish())
    }
    fn tools(&mut self) -> Vec<Tool> {
        self.watches.clear();
        let Ok(settings) = self.host.config.read() else {
            return vec![];
        };
        let folder = super::folder_id(&self.cwd).ok();
        let targets = settings
            .active()
            .filter(|r| settings.visible(r, &self.agent, folder.as_deref()))
            .map(|r| {
                (
                    r,
                    self.directory(r),
                    self.access(&settings, r, folder.clone()),
                )
            });
        let mut watches = Vec::new();
        let tools = self
            .host
            .discovery
            .list(&self.host, targets, &self.revision, &mut watches);
        self.watches = watches;
        tools
    }
    fn call(&mut self, call: Call) -> std::result::Result<ToolResult, UnknownTool> {
        self.call_value(call)
            .and_then(|v| serde_json::from_value(v).map_err(|_| UnknownTool))
    }
    fn call_value(&mut self, call: Call) -> std::result::Result<Value, UnknownTool> {
        match self.invoke(call) {
            Ok(value) => Ok(value),
            Err(Error::Invalid | Error::Changed) => Err(UnknownTool),
            Err(err) => Ok(json!(ToolResult::error(err.to_string()))),
        }
    }
}
