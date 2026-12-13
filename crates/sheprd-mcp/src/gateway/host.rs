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
struct Slot {
    record: Record,
    cwd: PathBuf,
    touched: Instant,
    session: Arc<Mutex<Option<Upstream>>>,
}
impl Slot {
    // The pool lock prevents acquiring another reference between the
    // count check and eviction. Never discard a slot with a waiting caller.
    fn abandoned(&self) -> bool {
        Arc::strong_count(&self.session) == 1
            && self.session.try_lock().is_ok_and(|guard| guard.is_none())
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
    pub(super) fn recent(&self) -> Result<super::Connections> {
        let settings = self.config.read()?;
        let mut active = super::Connections::default();
        if settings.sync
            && let Some(broker) = &self.config.broker
        {
            active.peers = broker.recent(&settings.fleet);
        }
        let pool = self.pool.lock().map_err(|_| Error::Remote)?;
        for slot in pool.iter() {
            if settings.find(&slot.record.server.name).ok() == Some(&slot.record)
                && settings.trusted(&slot.record)
                && let Ok(guard) = slot.session.try_lock()
                && let Some(upstream) = guard.as_ref()
                && !upstream.stopped()
            {
                active
                    .local
                    .insert(slot.record.server.name.clone(), upstream.tools.len());
            }
        }
        Ok(active)
    }
    pub(super) fn prune(&self) {
        let settings = self.config.read().unwrap_or_default();
        let Ok(mut pool) = self.pool.lock() else {
            return;
        };
        pool.retain(|slot| {
            !slot.abandoned()
                && !slot
                    .session
                    .try_lock()
                    .is_ok_and(|guard| guard.as_ref().is_some_and(Upstream::stopped))
                && slot.touched.elapsed() < Duration::from_secs(600)
                && settings
                    .active()
                    .any(|r| r == &slot.record && r.server.enabled && settings.trusted(r))
        });
    }
    pub fn handler(&self, agent: String, cwd: PathBuf) -> impl Handler + use<> {
        Gateway {
            host: self.clone(),
            revision: Arc::default(),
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
        let result = self.use_session(r, cwd, action);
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
        action: impl FnOnce(&mut Upstream) -> Result<T>,
    ) -> Result<T> {
        let session = {
            let mut pool = self.pool.lock().map_err(|_| Error::Remote)?;
            pool.retain(|s| {
                !s.abandoned()
                    && s.touched.elapsed() < Duration::from_secs(600)
                    && (s.record.id != r.id || s.record == *r)
            });
            if let Some(slot) = pool.iter_mut().find(|s| s.record == *r && s.cwd == cwd) {
                slot.touched = Instant::now();
                slot.session.clone()
            } else {
                if pool.len() >= 64 {
                    return Err(Error::Limit);
                }
                let session = Arc::default();
                pool.push(Slot {
                    record: r.clone(),
                    cwd: cwd.clone(),
                    touched: Instant::now(),
                    session: Arc::clone(&session),
                });
                session
            }
        };
        let mut guard = session.lock().map_err(|_| Error::Remote)?;
        let current = self.config.read()?;
        if current.find(&r.server.name)? != r || !current.trusted(r) || !r.server.enabled {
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
        if guard.is_none() {
            *guard = Some(Upstream::connect(&self.config, r, &cwd)?);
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
    host: Host,
    agent: String,
    cwd: PathBuf,
}
impl Gateway {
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
        if !settings.trusted(r) || !r.server.allows(&self.agent) || !r.server.permits(tool) {
            return Err(Error::Invalid);
        }
        self.host.with(r, self.directory(r), |up| {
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
        })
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
        self.revision.load(Ordering::Relaxed).hash(&mut hash);
        Some(hash.finish())
    }
    fn tools(&mut self) -> Vec<Tool> {
        let Ok(settings) = self.host.config.read() else {
            return vec![];
        };
        let targets = settings
            .active()
            .filter(|r| settings.trusted(r) && r.server.allows(&self.agent))
            .map(|r| (r, self.directory(r)));
        self.host
            .discovery
            .list(&self.host, targets, &self.revision)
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
