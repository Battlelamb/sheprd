//! Bounded local disk cache for chat `(cursor, transcript)` snapshots.
//!
//! All filesystem reads, writes, compression, and LRU evictions run off the UI
//! thread. Entries are stored in the user's private state directory (`0700` on
//! Unix) as private (`0600`) atomically-replaced gzip-compressed JSON files,
//! keyed by a SHA-256 hash of canonical route + endpoint ID so host names can
//! never influence paths.

#![forbid(unsafe_code)]

use crate::chat::{Route, Target};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sheprd_chat_protocol::{Cursor, Transcript, VERSION};
use sheprd_client::ConnectTarget;
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};

/// Magic prefix + format version for cache files.
const MAGIC: &[u8; 5] = b"SHPC\x01";
/// Subdirectory under the app's private state directory.
const DIR_NAME: &str = "chat-transcript-cache-v1";
/// Maximum compressed bytes per cached chat file (8 MiB).
pub(crate) const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum decompressed JSON bytes per cached chat file (32 MiB) to guard
/// against zip-bomb corruption.
pub(crate) const MAX_DECOMPRESSED_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum total bytes across all cached chat files on disk (128 MiB).
pub(crate) const MAX_CACHE_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum number of cached chat files kept on disk.
pub(crate) const MAX_CACHE_FILES: usize = 256;
/// Maximum pending writes coalesced in the background writer's mailbox.
const MAX_PENDING_WRITES: usize = 32;
/// Orphaned temporary files older than this are swept during eviction.
const STALE_TMP_AGE: Duration = Duration::from_secs(300);

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Bounds enforced by a [`Store`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) max_file_bytes: u64,
    pub(crate) max_decompressed_bytes: u64,
    pub(crate) max_cache_bytes: u64,
    pub(crate) max_cache_files: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_file_bytes: MAX_FILE_BYTES,
            max_decompressed_bytes: MAX_DECOMPRESSED_BYTES,
            max_cache_bytes: MAX_CACHE_BYTES,
            max_cache_files: MAX_CACHE_FILES,
        }
    }
}

/// Snapshot persisted in and restored from the local disk transcript cache.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CachedTranscript {
    pub(crate) cursor: Cursor,
    pub(crate) transcript: Transcript,
    pub(crate) history_loaded: bool,
}

/// Safe, fixed-width cache key derived from a chat's canonical route and
/// endpoint ID.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Key {
    hash: [u8; 32],
}

impl Key {
    pub(crate) fn for_target(target: &Target) -> Self {
        Self::from_parts(&target.route, target.endpoint.as_str())
    }

    pub(crate) fn from_parts(route: &Route, endpoint: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"sheprd-chat-cache-v1\0");
        hash_route(&mut hasher, route);
        hasher.update(b"\0");
        hasher.update(endpoint.as_bytes());
        Self {
            hash: hasher.finalize().into(),
        }
    }

    pub(crate) fn file_name(&self) -> String {
        let mut name = String::with_capacity(64 + 6);
        for byte in self.hash {
            use std::fmt::Write as _;
            let _ = write!(name, "{byte:02x}");
        }
        name.push_str(".cache");
        name
    }
}

fn hash_route(hasher: &mut Sha256, route: &Route) {
    match route {
        Route::Local => hasher.update(b"local"),
        Route::Ssh(host) => {
            hasher.update(b"ssh\0");
            hasher.update(host.as_bytes());
        }
        Route::Remote(target) => {
            hasher.update(b"remote\0");
            hash_connect_target(hasher, target);
        }
    }
}

fn hash_connect_target(hasher: &mut Sha256, target: &ConnectTarget) {
    match target {
        ConnectTarget::Local => hasher.update(b"local"),
        ConnectTarget::Session { name, development } => {
            hasher.update(b"session\0");
            hasher.update([u8::from(*development)]);
            hasher.update(b"\0");
            hasher.update(name.as_bytes());
        }
        ConnectTarget::Socket(path) => {
            hasher.update(b"socket\0");
            hasher.update(path.to_string_lossy().as_bytes());
        }
        ConnectTarget::Ssh { target, session } => {
            hasher.update(b"ssh\0");
            hasher.update(target.as_bytes());
            hasher.update(b"\0");
            hasher.update(session.as_bytes());
        }
        #[cfg(feature = "cloud")]
        ConnectTarget::Cloud {
            provider,
            account,
            id,
            session,
            ..
        } => {
            hasher.update(b"cloud\0");
            hasher.update(format!("{provider:?}").as_bytes());
            hasher.update(b"\0");
            hasher.update(account.as_bytes());
            hasher.update(b"\0");
            hasher.update(id.as_bytes());
            hasher.update(b"\0");
            hasher.update(session.as_bytes());
        }
        ConnectTarget::Wsl { distro, session } => {
            hasher.update(b"wsl\0");
            hasher.update(distro.as_bytes());
            hasher.update(b"\0");
            hasher.update(session.as_bytes());
        }
        ConnectTarget::Demo { host } => {
            hasher.update(b"demo\0");
            hasher.update(host.as_bytes());
        }
    }
}

#[derive(Serialize, Deserialize)]
struct CachedEntry {
    protocol_version: u32,
    key_hash: [u8; 32],
    cursor: Cursor,
    transcript: Transcript,
    #[serde(default)]
    history_loaded: bool,
}

/// On-disk cache storage rooted at a private directory. All methods perform
/// blocking disk I/O and must only be called on background threads.
#[derive(Debug)]
pub(crate) struct Store {
    root: PathBuf,
    limits: Limits,
    /// Serializes writes/evictions inside this process.
    write_lock: Mutex<()>,
}

impl Store {
    pub(crate) fn new(root: PathBuf, limits: Limits) -> Self {
        Self {
            root,
            limits,
            write_lock: Mutex::new(()),
        }
    }

    /// Reads and validates a [`CachedTranscript`] for `key`.
    /// Corrupt, wrong-version, oversized, or unreadable entries fall back
    /// gracefully to `None` (cleaning up corrupt cache files best-effort).
    pub(crate) fn load(&self, key: &Key) -> Option<CachedTranscript> {
        if !dir_is_private(&self.root) {
            return None;
        }
        let path = self.root.join(key.file_name());
        let file = open_for_read(&path)?;
        if !file_is_private(&file) {
            return None;
        }
        let mut raw = Vec::new();
        if file
            .take(self.limits.max_file_bytes.saturating_add(1))
            .read_to_end(&mut raw)
            .is_err()
        {
            return None;
        }
        if raw.len() as u64 > self.limits.max_file_bytes {
            let _ = fs::remove_file(&path);
            return None;
        }
        match decode(&raw, key, self.limits.max_decompressed_bytes) {
            Some(parsed) => {
                touch_mtime(&path);
                Some(parsed)
            }
            None => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    /// Compresses and atomically persists `item` for `key`, trimming older
    /// entries if needed so both uncompressed JSON and compressed sizes stay
    /// within [`Limits`], then enforces total cache caps via LRU eviction.
    pub(crate) fn save(&self, key: &Key, item: &CachedTranscript) -> io::Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ensure_private_dir(&self.root)?;
        let file_name = key.file_name();
        let dest = self.root.join(&file_name);
        let Some(encoded) = encode_bounded(key, item, self.limits)? else {
            // Do not keep a stale older snapshot if even the newest entry
            // exceeds the per-file limits.
            let _ = fs::remove_file(&dest);
            return Ok(());
        };
        let tmp_name = format!(
            ".tmp-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let tmp_path = self.root.join(&tmp_name);
        let write_result = (|| -> io::Result<()> {
            let mut file = create_private_file(&tmp_path)?;
            file.write_all(&encoded)?;
            file.flush()?;
            drop(file);
            fs::rename(&tmp_path, &dest)
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(error);
        }
        self.evict_lru(&file_name);
        Ok(())
    }

    fn evict_lru(&self, keep_name: &str) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        let now = SystemTime::now();
        let mut files: Vec<(SystemTime, String, u64)> = Vec::new();
        let mut total_bytes: u64 = 0;
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            if name.starts_with(".tmp-") {
                if let Ok(modified) = meta.modified()
                    && now.duration_since(modified).unwrap_or(Duration::ZERO) >= STALE_TMP_AGE
                {
                    let _ = fs::remove_file(entry.path());
                }
                continue;
            }
            if !name.ends_with(".cache") {
                continue;
            }
            let size = meta.len();
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(size);
            files.push((mtime, name, size));
        }
        if total_bytes <= self.limits.max_cache_bytes && files.len() <= self.limits.max_cache_files
        {
            return;
        }
        // Oldest mtime first; tie-break deterministically by file name.
        files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut count = files.len();
        for (_, name, size) in files {
            if total_bytes <= self.limits.max_cache_bytes && count <= self.limits.max_cache_files {
                break;
            }
            if name == keep_name {
                continue;
            }
            if fs::remove_file(self.root.join(&name)).is_ok() {
                total_bytes = total_bytes.saturating_sub(size);
                count = count.saturating_sub(1);
            }
        }
    }
}

/// Writer that caps buffered bytes so serializing an oversized transcript
/// aborts immediately rather than allocating unbounded memory.
struct LimitedVec {
    buf: Vec<u8>,
    limit: usize,
}

impl LimitedVec {
    fn new(limit: u64) -> Self {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        Self {
            buf: Vec::with_capacity(limit.min(4096)),
            limit,
        }
    }
}

impl Write for LimitedVec {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.limit {
            return Err(io::ErrorKind::WriteZero.into());
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serializes and compresses `entry`, returning `Ok(None)` if either the
/// uncompressed JSON exceeds `limits.max_decompressed_bytes` or the compressed
/// output exceeds `limits.max_file_bytes`.
fn try_encode(entry: &CachedEntry, limits: Limits) -> io::Result<Option<Vec<u8>>> {
    let mut json = LimitedVec::new(limits.max_decompressed_bytes);
    match serde_json::to_writer(&mut json, entry) {
        Ok(()) => {}
        Err(error) if error.io_error_kind() == Some(io::ErrorKind::WriteZero) => return Ok(None),
        Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
    }
    let mut out = Vec::with_capacity(MAGIC.len() + (json.buf.len() / 3).max(256));
    out.extend_from_slice(MAGIC);
    let mut encoder = GzEncoder::new(out, Compression::fast());
    encoder.write_all(&json.buf)?;
    let encoded = encoder.finish()?;
    if encoded.len() as u64 > limits.max_file_bytes {
        return Ok(None);
    }
    Ok(Some(encoded))
}

/// Encodes `item` within both compressed and uncompressed limits. When a long
/// conversation exceeds either limit, binary-searches the largest recent tail
/// of entries that fits (marking `truncated = true` and `history_loaded = false`
/// so older messages can still be paged on demand).
fn encode_bounded(
    key: &Key,
    item: &CachedTranscript,
    limits: Limits,
) -> io::Result<Option<Vec<u8>>> {
    let full = CachedEntry {
        protocol_version: VERSION,
        key_hash: key.hash,
        cursor: item.cursor,
        transcript: item.transcript.clone(),
        history_loaded: item.history_loaded,
    };
    if let Some(encoded) = try_encode(&full, limits)? {
        return Ok(Some(encoded));
    }
    let total = item.transcript.entries.len();
    if total <= 1 {
        return Ok(None);
    }
    let mut base = item.transcript.clone();
    base.entries.clear();
    base.truncated = true;
    let mut lo = 1usize;
    let mut hi = total - 1;
    let mut best: Option<Vec<u8>> = None;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        base.entries.clear();
        base.entries
            .extend_from_slice(&item.transcript.entries[total - mid..]);
        let candidate = CachedEntry {
            protocol_version: VERSION,
            key_hash: key.hash,
            cursor: item.cursor,
            transcript: base.clone(),
            history_loaded: false,
        };
        if let Some(encoded) = try_encode(&candidate, limits)? {
            best = Some(encoded);
            lo = mid + 1;
        } else {
            if mid <= 1 {
                break;
            }
            hi = mid - 1;
        }
    }
    Ok(best)
}

fn decode(bytes: &[u8], key: &Key, max_decompressed_bytes: u64) -> Option<CachedTranscript> {
    let payload = bytes.strip_prefix(MAGIC)?;
    let mut json = Vec::new();
    GzDecoder::new(payload)
        .take(max_decompressed_bytes.saturating_add(1))
        .read_to_end(&mut json)
        .ok()?;
    if json.len() as u64 > max_decompressed_bytes {
        return None;
    }
    let entry: CachedEntry = serde_json::from_slice(&json).ok()?;
    if entry.protocol_version != VERSION || entry.key_hash != key.hash {
        return None;
    }
    Some(CachedTranscript {
        cursor: entry.cursor,
        transcript: entry.transcript,
        history_loaded: entry.history_loaded,
    })
}

#[cfg(unix)]
fn ensure_private_dir(root: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if let Ok(meta) = fs::symlink_metadata(root) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if meta.mode() & 0o777 != 0o700 {
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        }
        return Ok(());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn ensure_private_dir(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root)
}

#[cfg(unix)]
fn dir_is_private(root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(root).is_ok_and(|meta| {
        !meta.file_type().is_symlink()
            && meta.is_dir()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0
    })
}

#[cfg(not(unix))]
fn dir_is_private(root: &Path) -> bool {
    fs::symlink_metadata(root).is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir())
}

#[cfg(unix)]
fn open_for_read(path: &Path) -> Option<File> {
    use rustix::fs::{Mode, OFlags, open};
    open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()
    .map(File::from)
}

#[cfg(not(unix))]
fn open_for_read(path: &Path) -> Option<File> {
    if fs::symlink_metadata(path)
        .ok()
        .is_none_or(|meta| meta.file_type().is_symlink() || !meta.is_file())
    {
        return None;
    }
    File::open(path).ok()
}

#[cfg(unix)]
fn file_is_private(file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.metadata().is_ok_and(|meta| {
        meta.is_file()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1
    })
}

#[cfg(not(unix))]
fn file_is_private(file: &File) -> bool {
    file.metadata().is_ok_and(|meta| meta.is_file())
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    // Enforce 0o600 even if umask differed or was permissive.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn touch_mtime(path: &Path) {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};
        if let Ok(fd) = open(
            path,
            OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            let _ = File::from(fd).set_modified(SystemTime::now());
        }
    }
    #[cfg(not(unix))]
    {
        if let Ok(file) = OpenOptions::new().write(true).open(path) {
            let _ = file.set_modified(SystemTime::now());
        }
    }
}

/// Coalescing bounded mailbox for the single background cache writer thread.
#[derive(Default)]
struct WriteQueue {
    closed: bool,
    order: VecDeque<Key>,
    items: HashMap<Key, CachedTranscript>,
}

struct CacheWriter {
    state: Arc<(Mutex<WriteQueue>, Condvar)>,
    worker: JoinHandle<()>,
}

impl CacheWriter {
    fn start(store: Arc<Store>) -> io::Result<Self> {
        let state = Arc::new((Mutex::new(WriteQueue::default()), Condvar::new()));
        let shared = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("herdr-gui-chat-cache".into())
            .spawn(move || {
                let (lock, ready) = &*shared;
                loop {
                    let next = {
                        let mut queue = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        while queue.order.is_empty() && !queue.closed {
                            queue = ready.wait(queue).unwrap_or_else(PoisonError::into_inner);
                        }
                        if let Some(key) = queue.order.pop_front() {
                            queue.items.remove(&key).map(|item| (key, item))
                        } else {
                            break;
                        }
                    };
                    if let Some((key, item)) = next
                        && let Err(error) = store.save(&key, &item)
                    {
                        tracing::debug!(%error, "Cannot write chat transcript cache entry");
                    }
                }
            })?;
        Ok(Self { state, worker })
    }

    fn enqueue(&self, key: Key, item: CachedTranscript) {
        let (lock, ready) = &*self.state;
        let mut queue = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.closed {
            return;
        }
        let existed = queue.items.insert(key.clone(), item).is_some();
        if !existed {
            if queue.order.len() >= MAX_PENDING_WRITES
                && let Some(evicted) = queue.order.pop_front()
            {
                queue.items.remove(&evicted);
            }
            queue.order.push_back(key);
        }
        ready.notify_one();
    }

    fn finish(self) {
        let (lock, ready) = &*self.state;
        {
            let mut queue = lock.lock().unwrap_or_else(PoisonError::into_inner);
            queue.closed = true;
            ready.notify_all();
        }
        if self.worker.join().is_err() {
            tracing::warn!("Chat transcript cache writer panicked");
        }
    }
}

/// App-wide handle to the bounded local disk transcript cache.
/// Defaults to disabled (used by tests and demo mode so they never touch the
/// user's state directory).
#[derive(Default)]
pub(crate) struct TranscriptCache {
    store: Option<Arc<Store>>,
    writer: Option<CacheWriter>,
}

impl Global for TranscriptCache {}

impl TranscriptCache {
    /// Opens the user's private transcript cache directory and starts its
    /// background writer thread. Called before GPUI starts (in [`crate::app::stores`]).
    /// A secondary app reads the cache but leaves writing it to the primary
    /// (see [`crate::instance`]), so neither replaces the other's entries.
    pub(crate) fn load() -> Self {
        let Some(root) = crate::preferences::state_dir().map(|dir| dir.join(DIR_NAME)) else {
            return Self::default();
        };
        if crate::instance::is_secondary() {
            return Self::read_only(root, Limits::default());
        }
        Self::in_dir(root, Limits::default())
    }

    /// Reads the cache in `root` without a writer: saves are dropped.
    fn read_only(root: PathBuf, limits: Limits) -> Self {
        Self {
            store: Some(Arc::new(Store::new(root, limits))),
            writer: None,
        }
    }

    /// Creates a cache backed by `root` with `limits`.
    pub(crate) fn in_dir(root: PathBuf, limits: Limits) -> Self {
        let store = Arc::new(Store::new(root, limits));
        let writer = CacheWriter::start(Arc::clone(&store))
            .inspect_err(
                |error| tracing::warn!(%error, "Cannot start chat transcript cache worker"),
            )
            .ok();
        Self {
            store: Some(store),
            writer,
        }
    }

    pub(crate) fn install(self, cx: &mut App) {
        cx.set_global(self);
        cx.on_app_quit(|cx| {
            let writer = cx.global_mut::<Self>().writer.take();
            cx.background_executor().spawn(async move {
                if let Some(writer) = writer {
                    writer.finish();
                }
            })
        })
        .detach();
    }

    pub(crate) fn is_enabled(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|cache| cache.store.is_some())
    }

    pub(crate) fn store(cx: &App) -> Option<Arc<Store>> {
        cx.try_global::<Self>()
            .and_then(|cache| cache.store.clone())
    }

    pub(crate) fn save(cx: &App, target: &Target, item: CachedTranscript) {
        let Some(writer) = cx
            .try_global::<Self>()
            .and_then(|cache| cache.writer.as_ref())
        else {
            return;
        };
        writer.enqueue(Key::for_target(target), item);
    }

    #[cfg(test)]
    pub(crate) fn finish(&mut self) {
        if let Some(writer) = self.writer.take() {
            writer.finish();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
