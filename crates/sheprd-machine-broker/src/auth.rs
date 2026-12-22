//! Hashed bearer token store for the broker's Streamable HTTP MCP endpoint.
//!
//! Raw tokens (`shvm_<64 hex chars>`) are returned once at creation time and
//! never persisted to disk or logged. The on-disk JSON store keeps only
//! SHA-256 digests and metadata in a private `0600` file, written atomically.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sheprd_machine_broker_client::protocol::{MAX_OWNER_BYTES, Owner, OwnerKind};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const TOKEN_PREFIX: &str = "shvm_";
const MAX_TOKENS: usize = 64;
const MAX_STORE_BYTES: u64 = 256 * 1024;
/// How stale "last used" may be, so that a busy agent does not rewrite the
/// store with every request.
const USED_STEP_SECONDS: u64 = 60;

/// Non-secret metadata for one issued MCP bearer token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSummary {
    pub id: String,
    pub label: String,
    pub owner_kind: OwnerKind,
    pub created_at_unix: u64,
    pub revoked: bool,
    /// When it last let a client in, to the minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_unix: Option<u64>,
}

impl TokenSummary {
    /// Builds the broker [`Owner`] identity represented by this token.
    pub fn to_owner(&self) -> Result<Owner> {
        Ok(Owner::new(
            format!("mcp-token-{}", self.id),
            self.label.clone(),
            self.owner_kind,
        )?)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredToken {
    id: String,
    label: String,
    owner_kind: OwnerKind,
    sha256_hex: String,
    created_at_unix: u64,
    revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_used_unix: Option<u64>,
}

impl StoredToken {
    fn summary(&self) -> TokenSummary {
        TokenSummary {
            id: self.id.clone(),
            label: self.label.clone(),
            owner_kind: self.owner_kind,
            created_at_unix: self.created_at_unix,
            revoked: self.revoked,
            last_used_unix: self.last_used_unix,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    tokens: Vec<StoredToken>,
}

/// Thread-safe and process-safe handle to a private on-disk hashed bearer token
/// store. Serializes both intra-process threads and cross-process callers
/// (broker daemon, CLI, and menu bar app) using an advisory lock on a sibling
/// `.lock` file so concurrent writes can never overwrite a revocation.
pub struct TokenStore {
    path: PathBuf,
    lock: Mutex<()>,
}

struct StoreLockGuard<'a> {
    _thread_guard: std::sync::MutexGuard<'a, ()>,
    _file_lock: Option<fs::File>,
}

impl TokenStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock_path(&self) -> PathBuf {
        let mut os = self.path.as_os_str().to_os_string();
        os.push(".lock");
        PathBuf::from(os)
    }

    fn lock_exclusive(&self) -> Result<StoreLockGuard<'_>> {
        let thread_guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let file = open_lock_file(&self.path, &self.lock_path(), true)?;
        file.lock()?;
        Ok(StoreLockGuard {
            _thread_guard: thread_guard,
            _file_lock: Some(file),
        })
    }

    fn lock_shared(&self) -> Result<StoreLockGuard<'_>> {
        let thread_guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lock_path = self.lock_path();
        let file = match open_lock_file(&self.path, &lock_path, false) {
            Ok(file) => {
                file.lock_shared()?;
                Some(file)
            }
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(StoreLockGuard {
            _thread_guard: thread_guard,
            _file_lock: file,
        })
    }

    /// Issues a new bearer token for an `Agent` or `Automation` client.
    ///
    /// Returns `(summary, raw_token)`. The raw token is never stored or logged.
    pub fn create(
        &self,
        label: impl Into<String>,
        owner_kind: OwnerKind,
    ) -> Result<(TokenSummary, String)> {
        if owner_kind == OwnerKind::Human {
            return Err(Error::InvalidRequest(
                "MCP bearer tokens may only be issued for agent or automation clients".into(),
            ));
        }
        let label = label.into();
        let trimmed = label.trim();
        if trimmed.is_empty()
            || label.len() > MAX_OWNER_BYTES
            || label.chars().any(char::is_control)
        {
            return Err(Error::InvalidRequest(
                "token label must be non-empty printable text (<= 128 bytes)".into(),
            ));
        }

        let _guard = self.lock_exclusive()?;
        let mut store = self.load_locked()?;
        let active = store.tokens.iter().filter(|token| !token.revoked).count();
        if active >= MAX_TOKENS {
            return Err(Error::Busy(format!(
                "token limit reached ({MAX_TOKENS} active tokens); revoke unused tokens first"
            )));
        }

        let mut id_bytes = [0u8; 6];
        fill_random(&mut id_bytes)?;
        let id = hex_encode(&id_bytes);

        let mut secret = [0u8; 32];
        fill_random(&mut secret)?;
        let raw_token = format!("{TOKEN_PREFIX}{}", hex_encode(&secret));
        let digest = sha256_bytes(raw_token.as_bytes());
        let record = StoredToken {
            id,
            label: trimmed.to_owned(),
            owner_kind,
            sha256_hex: hex_encode(&digest),
            created_at_unix: now_unix(),
            revoked: false,
            last_used_unix: None,
        };
        let summary = record.summary();
        store.tokens.push(record);
        // Prune oldest revoked entries so the store file stays bounded.
        if store.tokens.len() > MAX_TOKENS * 2 {
            let mut excess = store.tokens.len() - MAX_TOKENS * 2;
            store.tokens.retain(|token| {
                if excess > 0 && token.revoked {
                    excess -= 1;
                    false
                } else {
                    true
                }
            });
        }
        self.save_locked(&store)?;
        Ok((summary, raw_token))
    }

    /// Verifies `raw_token` in constant time against all active tokens on disk,
    /// and notes that it was used.
    pub fn verify(&self, raw_token: &str) -> Result<Option<TokenSummary>> {
        let mut matched = self.find(raw_token)?;
        if let Some(token) = &mut matched {
            let now = now_unix();
            let stale = token
                .last_used_unix
                .is_none_or(|used| now.saturating_sub(used) >= USED_STEP_SECONDS);
            if stale {
                // Only a note for the person: failing to write it refuses nobody.
                match self.note_used(&token.id, now) {
                    Ok(()) => token.last_used_unix = Some(now),
                    Err(error) => tracing::warn!(%error, "Cannot note that an access key was used"),
                }
            }
        }
        Ok(matched)
    }

    fn note_used(&self, id: &str, now: u64) -> Result<()> {
        let _guard = self.lock_exclusive()?;
        let mut store = self.load_locked()?;
        if let Some(token) = store.tokens.iter_mut().find(|token| token.id == id) {
            token.last_used_unix = Some(now);
            self.save_locked(&store)?;
        }
        Ok(())
    }

    fn find(&self, raw_token: &str) -> Result<Option<TokenSummary>> {
        if !raw_token.starts_with(TOKEN_PREFIX) || raw_token.len() > 256 {
            return Ok(None);
        }
        let candidate = sha256_bytes(raw_token.as_bytes());
        let _guard = self.lock_shared()?;
        let store = self.load_locked()?;
        let mut matched: Option<TokenSummary> = None;
        for record in &store.tokens {
            if record.revoked {
                continue;
            }
            if let Some(stored) = hex_decode_32(&record.sha256_hex)
                && ct_eq(&candidate, &stored)
            {
                matched = Some(record.summary());
            }
        }
        Ok(matched)
    }

    /// Returns whether `token_id` currently exists and has not been revoked.
    pub fn is_active(&self, token_id: &str) -> Result<bool> {
        let _guard = self.lock_shared()?;
        let store = self.load_locked()?;
        Ok(store
            .tokens
            .iter()
            .any(|token| token.id == token_id && !token.revoked))
    }

    /// Lists all token summaries (never hashes or raw secrets).
    pub fn list(&self) -> Result<Vec<TokenSummary>> {
        let _guard = self.lock_shared()?;
        let store = self.load_locked()?;
        Ok(store.tokens.iter().map(StoredToken::summary).collect())
    }

    /// Counts currently active (non-revoked) tokens.
    pub fn active_count(&self) -> Result<usize> {
        Ok(self.list()?.into_iter().filter(|t| !t.revoked).count())
    }

    /// Revokes one token by ID. Returns `true` if an active token was revoked.
    pub fn revoke(&self, id: &str) -> Result<bool> {
        let _guard = self.lock_exclusive()?;
        let mut store = self.load_locked()?;
        let mut changed = false;
        for token in &mut store.tokens {
            if token.id == id && !token.revoked {
                token.revoked = true;
                changed = true;
            }
        }
        if changed {
            self.save_locked(&store)?;
        }
        Ok(changed)
    }

    /// Revokes all active tokens. Returns how many tokens were revoked.
    pub fn revoke_all(&self) -> Result<usize> {
        let _guard = self.lock_exclusive()?;
        let mut store = self.load_locked()?;
        let mut count = 0usize;
        for token in &mut store.tokens {
            if !token.revoked {
                token.revoked = true;
                count += 1;
            }
        }
        if count > 0 {
            self.save_locked(&store)?;
        }
        Ok(count)
    }

    fn load_locked(&self) -> Result<StoreFile> {
        match fs::symlink_metadata(&self.path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(Error::InvalidRequest(format!(
                        "refusing symlinked token store at {}",
                        self.path.display()
                    )));
                }
                if meta.len() > MAX_STORE_BYTES {
                    return Err(Error::InvalidRequest(format!(
                        "token store {} exceeds {MAX_STORE_BYTES} bytes",
                        self.path.display()
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(StoreFile {
                    version: 1,
                    tokens: Vec::new(),
                });
            }
            Err(error) => return Err(Error::Io(error)),
        }
        let bytes = fs::read(&self.path)?;
        let store: StoreFile = serde_json::from_slice(&bytes)
            .map_err(|error| Error::Internal(format!("invalid token store JSON: {error}")))?;
        Ok(store)
    }

    fn save_locked(&self, store: &StoreFile) -> Result<()> {
        let mut payload = StoreFile {
            version: 1,
            tokens: store.tokens.clone(),
        };
        payload.version = 1;
        let json = serde_json::to_vec_pretty(&payload)
            .map_err(|error| Error::Internal(format!("failed to encode token store: {error}")))?;
        replace_private_file(&self.path, &json)
    }
}

/// Puts `bytes` at `path`, whole or not at all, readable by this user alone.
pub(crate) fn replace_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Err(Error::InvalidRequest(format!(
            "{} has no parent folder",
            path.display()
        )));
    };
    ensure_private_parent(parent)?;
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(Error::InvalidRequest(format!(
            "refusing to overwrite the symlink at {}",
            path.display()
        )));
    }
    let mut nonce = [0u8; 6];
    fill_random(&mut nonce)?;
    let staged = parent.join(format!(".machine-broker-{}.tmp", hex_encode(&nonce)));
    let written = write_private_file(&staged, bytes)
        .and_then(|()| fs::rename(&staged, path).map_err(Error::Io));
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written
}

fn open_lock_file(store_path: &Path, lock_path: &Path, create: bool) -> Result<fs::File> {
    if create {
        let Some(parent) = store_path.parent() else {
            return Err(Error::InvalidRequest(
                "token store path has no parent".into(),
            ));
        };
        ensure_private_parent(parent)?;
    }
    if let Ok(meta) = fs::symlink_metadata(lock_path)
        && meta.file_type().is_symlink()
    {
        return Err(Error::InvalidRequest(format!(
            "refusing symlinked token lock at {}",
            lock_path.display()
        )));
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(create).create(create);
    #[cfg(unix)]
    if create {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    Ok(opts.open(lock_path)?)
}

fn ensure_private_parent(parent: &Path) -> Result<()> {
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::symlink_metadata(parent)?;
        if meta.file_type().is_symlink() {
            return Err(Error::InvalidRequest(format!(
                "refusing symlinked token store directory {}",
                parent.display()
            )));
        }
        let mode = meta.permissions().mode() & 0o7777;
        let group_or_world_writable = (mode & 0o022) != 0;
        let sticky = (mode & 0o1000) != 0;
        if group_or_world_writable && !sticky {
            return Err(Error::InvalidRequest(format!(
                "refusing to store tokens in group/world-writable directory {}",
                parent.display()
            )));
        }
        if !sticky {
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

pub(crate) fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?
    };
    #[cfg(not(unix))]
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;

    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn fill_random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf)
        .map_err(|error| Error::Internal(format!("system RNG unavailable: {error}")))
}

fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(input);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= std::hint::black_box(a[i]) ^ std::hint::black_box(b[i]);
    }
    std::hint::black_box(diff) == 0
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

#[cfg(test)]
mod tests;
