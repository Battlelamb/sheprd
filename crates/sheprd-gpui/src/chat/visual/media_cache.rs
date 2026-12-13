//! Bounded local content-addressed media blob cache (`sha256` -> raw decoded
//! image bytes) in the user's private state directory (`0700`/`0600` on Unix).
//!
//! All filesystem I/O and SHA-256 verification happen on background workers,
//! never on the GPUI UI thread. Media IDs and image bytes from remote hosts
//! are treated as untrusted: IDs are strictly validated as 64 lowercase hex
//! chars before touching the filesystem, and bytes are verified against their
//! SHA-256 ID on both read and write.

use std::{
    fs::{self, File},
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use base64::Engine as _;
use image::ImageFormat;
use sheprd_chat_protocol::{Image, ImageType, MAX_IMAGE_DATA, sha256_hex, valid_media_id};

use super::{Error, Output, Result, decode_bytes};

/// Default disk cache cap across all chat sessions (128 MiB).
pub(crate) const MAX_MEDIA_CACHE_BYTES: u64 = 128 * 1024 * 1024;
/// Subdirectory under the user's private state directory.
const CACHE_SUBDIR: &str = "chat-media-v1";
/// Maximum decoded image bytes accepted in one blob.
const MAX_BLOB_BYTES: usize = MAX_IMAGE_DATA;
/// Extension for cached blobs so temp files and foreign files are ignored.
const BLOB_EXT: &str = "blob";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Local content-addressed blob cache bounded by total bytes with LRU eviction.
#[derive(Clone, Debug)]
pub(crate) struct MediaCache {
    max_bytes: u64,
    root: PathBuf,
}

impl MediaCache {
    /// Opens the default cache inside the user's private state directory.
    pub(crate) fn default_cache() -> Option<Self> {
        let root = crate::preferences::state_dir()?.join(CACHE_SUBDIR);
        Some(Self::new(root, MAX_MEDIA_CACHE_BYTES))
    }

    /// Opens a cache rooted at `root` with a byte cap of `max_bytes`.
    pub(crate) fn new(root: PathBuf, max_bytes: u64) -> Self {
        Self { max_bytes, root }
    }

    /// Reads and cryptographically verifies the cached image bytes for
    /// `media_id`. Returns `None` on miss, invalid ID, unsafe file, or
    /// digest mismatch (removing corrupt blobs).
    pub(crate) fn get(&self, media_id: &str) -> Option<Vec<u8>> {
        let path = self.blob_path(media_id)?;
        let file = open_private_read(&path)?;
        let mut bytes = Vec::new();
        let limit = (MAX_BLOB_BYTES as u64).saturating_add(1);
        file.take(limit).read_to_end(&mut bytes).ok()?;
        if bytes.is_empty() || bytes.len() > MAX_BLOB_BYTES {
            let _ = fs::remove_file(&path);
            return None;
        }
        if sha256_hex(&bytes) != media_id {
            let _ = fs::remove_file(&path);
            return None;
        }
        touch_mtime(&path);
        Some(bytes)
    }

    /// Atomically writes verified `bytes` under `media_id`, creating the cache
    /// directory privately (`0700`) and each blob privately (`0600`), then
    /// evicting oldest blobs if total size exceeds `max_bytes`.
    pub(crate) fn put(&self, media_id: &str, bytes: &[u8]) -> bool {
        if bytes.is_empty() || bytes.len() > MAX_BLOB_BYTES || self.max_bytes == 0 {
            return false;
        }
        let Some(path) = self.blob_path(media_id) else {
            return false;
        };
        if sha256_hex(bytes) != media_id {
            return false;
        }
        if !ensure_private_dir(&self.root) {
            return false;
        }
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_name = format!(".{media_id}.{}-{seq}.tmp", std::process::id());
        let temp_path = self.root.join(temp_name);
        let written = create_private_file(&temp_path)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                file.flush()
            })
            .and_then(|()| fs::rename(&temp_path, &path));
        if written.is_err() {
            let _ = fs::remove_file(&temp_path);
            return false;
        }
        self.evict_to_cap(path.file_name().and_then(|name| name.to_str()));
        true
    }

    fn blob_path(&self, media_id: &str) -> Option<PathBuf> {
        if !valid_media_id(media_id) {
            return None;
        }
        Some(self.root.join(format!("{media_id}.{BLOB_EXT}")))
    }

    /// Enforces `self.max_bytes` by removing least-recently-used `.blob` files,
    /// preserving `keep_name` so a newly written blob is never immediately lost.
    fn evict_to_cap(&self, keep_name: Option<&str>) {
        let Ok(read_dir) = fs::read_dir(&self.root) else {
            return;
        };
        let mut entries: Vec<(PathBuf, String, u64, SystemTime)> = Vec::new();
        let mut total: u64 = 0;
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some(BLOB_EXT) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };
            let len = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total = total.saturating_add(len);
            entries.push((path, name, len, modified));
        }
        if total <= self.max_bytes {
            return;
        }
        // Oldest mtime first; tie-break by filename for deterministic eviction.
        entries.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.1.cmp(&b.1)));
        for (path, name, len, _) in entries {
            if total <= self.max_bytes {
                break;
            }
            if keep_name == Some(name.as_str()) {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

/// Checks the local blob cache for `media_id` and decodes on a hit, or reports
/// a cache miss so the pane requests it over the wire. Runs off the UI thread.
pub(crate) fn lookup_cached(
    cache: Option<&MediaCache>,
    media_id: &str,
    kind: ImageType,
) -> Result<Output> {
    if !valid_media_id(media_id) {
        return Err(Error::MediaUnavailable);
    }
    if let Some(bytes) = cache.and_then(|cache| cache.get(media_id)) {
        return decode_bytes(bytes, image_format(kind), true).map(Output::Image);
    }
    Ok(Output::LazyMediaMiss {
        kind,
        media_id: media_id.to_owned(),
    })
}

/// Decodes a remote `ServerMessage::Media` payload, verifies its SHA-256
/// digest matches `media_id`, caches the verified raw bytes on disk, and
/// produces the texture. Runs off the UI thread.
pub(crate) fn decode_and_cache(
    cache: Option<&MediaCache>,
    media_id: &str,
    image: &Image,
) -> Result<Output> {
    if !valid_media_id(media_id) {
        return Err(Error::MediaUnavailable);
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&image.data)
        .map_err(Error::Base64)?;
    if sha256_hex(&bytes) != media_id {
        return Err(Error::MediaMismatch);
    }
    let drawn = decode_bytes(bytes.clone(), image_format(image.kind), true)?;
    if let Some(cache) = cache {
        cache.put(media_id, &bytes);
    }
    Ok(Output::Image(drawn))
}

fn image_format(kind: ImageType) -> ImageFormat {
    match kind {
        ImageType::Gif => ImageFormat::Gif,
        ImageType::Jpeg => ImageFormat::Jpeg,
        ImageType::Png => ImageFormat::Png,
        ImageType::Webp => ImageFormat::WebP,
    }
}

fn ensure_private_dir(dir: &Path) -> bool {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if meta.uid() != rustix::process::geteuid().as_raw() {
                return false;
            }
            if meta.mode() & 0o777 != 0o700 {
                let _ =
                    fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
            }
        }
        return true;
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let created = builder.create(dir).is_ok();
    #[cfg(unix)]
    if created {
        let _ = fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    }
    created
}

fn create_private_file(path: &Path) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(unix)]
fn open_private_read(path: &Path) -> Option<File> {
    use rustix::fs::{Mode, OFlags, open};
    use std::os::unix::fs::MetadataExt as _;
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let file = File::from(fd);
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.uid() != rustix::process::geteuid().as_raw() {
        return None;
    }
    Some(file)
}

#[cfg(not(unix))]
fn open_private_read(path: &Path) -> Option<File> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    File::open(path).ok()
}

fn touch_mtime(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}
