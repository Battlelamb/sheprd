//! Bounded rotating raw-byte scrollback ring-log (`RingLog`) and replay
//! sanitization (`sanitize_replay`).
//!
//! Each terminal owns a private directory `scrollback/<terminal_id>/` holding
//! at most two segment files (`a.log` and `b.log`), each capped at
//! [`DEFAULT_SEGMENT_BYTES`] (4 MiB payload, 8 MiB total retained history).
//! Every segment starts with a fixed 24-byte header recording its monotonic
//! generation and base byte offset so ordering and `ring_seq` survive daemon
//! restarts and OS reboots without depending on filesystem `mtime` resolution.

mod sanitize;

use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub use sanitize::{REPLAY_RESET_SUFFIX, sanitize_live_scrollback, sanitize_replay};

use crate::{Error, Result, paths::ensure_private_dir};

/// Default per-segment payload cap (4 MiB; 2 segments = 8 MiB total).
pub const DEFAULT_SEGMENT_BYTES: u64 = 4 * 1024 * 1024;

/// Number of rotating segment files (`a.log`, `b.log`).
pub const MAX_SEGMENTS: usize = 2;

const HEADER_MAGIC: [u8; 8] = *b"SRING001";
const HEADER_LEN: u64 = 24;

const SEGMENT_NAMES: [&str; MAX_SEGMENTS] = ["a.log", "b.log"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SegmentHeader {
    generation: u64,
    base_offset: u64,
}

impl SegmentHeader {
    fn encode(self) -> [u8; 24] {
        let mut buf = [0u8; 24];
        buf[0..8].copy_from_slice(&HEADER_MAGIC);
        buf[8..16].copy_from_slice(&self.generation.to_le_bytes());
        buf[16..24].copy_from_slice(&self.base_offset.to_le_bytes());
        buf
    }

    fn decode(buf: &[u8; 24]) -> Option<Self> {
        if buf[0..8] != HEADER_MAGIC {
            return None;
        }
        let generation = u64::from_le_bytes(buf[8..16].try_into().ok()?);
        let base_offset = u64::from_le_bytes(buf[16..24].try_into().ok()?);
        Some(Self {
            generation,
            base_offset,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct SegmentMeta {
    generation: u64,
    base_offset: u64,
    payload_len: u64,
}

/// Bounded 2-segment rotating raw-byte scrollback log on disk.
#[derive(Debug)]
pub struct RingLog {
    dir: PathBuf,
    segment_bytes: u64,
    active_slot: usize,
    active_file: File,
    active_generation: u64,
    active_len: u64,
    older_len: u64,
    ring_seq: u64,
}

impl RingLog {
    /// Opens or creates a [`RingLog`] in `dir` with the default 4 MiB segment cap.
    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_with_segment_size(dir, DEFAULT_SEGMENT_BYTES)
    }

    /// Opens or creates a [`RingLog`] in `dir` with a custom per-segment payload cap.
    pub fn open_with_segment_size(dir: &Path, segment_bytes: u64) -> Result<Self> {
        if segment_bytes == 0 {
            return Err(Error::InvalidSegmentSize {
                bytes: segment_bytes,
            });
        }
        ensure_private_dir(dir)?;

        let meta_a = probe_segment(&dir.join(SEGMENT_NAMES[0]), segment_bytes)?;
        let meta_b = probe_segment(&dir.join(SEGMENT_NAMES[1]), segment_bytes)?;

        match (meta_a, meta_b) {
            (None, None) => {
                let header = SegmentHeader {
                    generation: 1,
                    base_offset: 0,
                };
                let active_file = create_segment(&dir.join(SEGMENT_NAMES[0]), header)?;
                Ok(Self {
                    dir: dir.to_owned(),
                    segment_bytes,
                    active_slot: 0,
                    active_file,
                    active_generation: 1,
                    active_len: 0,
                    older_len: 0,
                    ring_seq: 0,
                })
            }
            (Some(a), None) => Self::resume(dir, segment_bytes, 0, a, None),
            (None, Some(b)) => Self::resume(dir, segment_bytes, 1, b, None),
            (Some(a), Some(b)) => {
                if a.generation >= b.generation {
                    Self::resume(dir, segment_bytes, 0, a, Some(b))
                } else {
                    Self::resume(dir, segment_bytes, 1, b, Some(a))
                }
            }
        }
    }

    fn resume(
        dir: &Path,
        segment_bytes: u64,
        active_slot: usize,
        active: SegmentMeta,
        older: Option<SegmentMeta>,
    ) -> Result<Self> {
        let mut active_file = open_rw(&dir.join(SEGMENT_NAMES[active_slot]))?;
        active_file.seek(SeekFrom::Start(HEADER_LEN + active.payload_len))?;
        Ok(Self {
            dir: dir.to_owned(),
            segment_bytes,
            active_slot,
            active_file,
            active_generation: active.generation,
            active_len: active.payload_len,
            older_len: older.map_or(0, |m| m.payload_len),
            ring_seq: active.base_offset.saturating_add(active.payload_len),
        })
    }

    /// Per-segment payload limit in bytes.
    pub fn segment_bytes(&self) -> u64 {
        self.segment_bytes
    }

    /// Total retained payload bytes across both segments (at most `2 * segment_bytes`).
    pub fn len(&self) -> u64 {
        self.older_len.saturating_add(self.active_len)
    }

    /// Returns `true` if no payload bytes have been written yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Monotonic total byte offset appended to this ring-log (persisted across reopens).
    pub fn ring_seq(&self) -> u64 {
        self.ring_seq
    }

    /// Appends raw terminal bytes, rotating between `a.log` and `b.log` while
    /// keeping on-disk payload bounded to `2 * segment_bytes`. Returns the new
    /// [`Self::ring_seq`].
    pub fn append(&mut self, bytes: &[u8]) -> Result<u64> {
        if bytes.is_empty() {
            return Ok(self.ring_seq);
        }

        let max_retained = self.segment_bytes.saturating_mul(MAX_SEGMENTS as u64);
        let mut remaining = bytes;

        // If a single write exceeds total ring capacity, advance `ring_seq`
        // past the unretainable prefix so we never perform unbounded disk I/O.
        if (remaining.len() as u64) > max_retained {
            let skip = (remaining.len() as u64) - max_retained;
            let skip_usize = usize::try_from(skip).unwrap_or(remaining.len());
            self.ring_seq = self.ring_seq.saturating_add(skip);
            remaining = &remaining[skip_usize..];
            self.rotate_fresh()?;
        }

        while !remaining.is_empty() {
            if self.active_len >= self.segment_bytes {
                self.rotate()?;
            }
            let space = self.segment_bytes - self.active_len;
            let take = usize::try_from(space).map_or(remaining.len(), |s| s.min(remaining.len()));
            self.active_file.write_all(&remaining[..take])?;
            self.active_len += take as u64;
            self.ring_seq = self.ring_seq.saturating_add(take as u64);
            remaining = &remaining[take..];
        }

        Ok(self.ring_seq)
    }

    /// Flushes buffered writes to disk (`sync_data`).
    pub fn flush(&mut self) -> Result<()> {
        self.active_file.flush()?;
        self.active_file.sync_data()?;
        Ok(())
    }

    /// Reads up to the trailing `max_bytes` raw bytes from the ring-log.
    pub fn read_tail(&self, max_bytes: usize) -> Result<Vec<u8>> {
        if max_bytes == 0 || self.is_empty() {
            return Ok(Vec::new());
        }
        let total = self.len();
        let want = (max_bytes as u64).min(total);
        let want_usize = usize::try_from(want).unwrap_or(usize::MAX);
        let mut out = Vec::with_capacity(want_usize);

        let from_active = want.min(self.active_len);
        let from_older = want - from_active;

        if from_older > 0 {
            let older_slot = 1 - self.active_slot;
            let older_start = self.older_len - from_older;
            read_segment_slice(
                &self.dir.join(SEGMENT_NAMES[older_slot]),
                older_start,
                from_older,
                &mut out,
            )?;
        }

        if from_active > 0 {
            let active_start = self.active_len - from_active;
            read_segment_slice(
                &self.dir.join(SEGMENT_NAMES[self.active_slot]),
                active_start,
                from_active,
                &mut out,
            )?;
        }

        Ok(out)
    }

    /// Reads all currently retained raw bytes (at most `2 * segment_bytes`).
    pub fn read_all(&self) -> Result<Vec<u8>> {
        let cap = usize::try_from(self.len()).unwrap_or(usize::MAX);
        self.read_tail(cap)
    }

    /// Reads up to `max_bytes` raw tail bytes and applies [`sanitize_replay`]
    /// (for post-reboot revival, appending the reset suffix).
    pub fn read_tail_sanitized(&self, max_bytes: usize) -> Result<Vec<u8>> {
        let raw = self.read_tail(max_bytes)?;
        Ok(sanitize_replay(&raw))
    }

    /// Reads up to `max_bytes` raw tail bytes and applies
    /// [`sanitize_live_scrollback`] (preserving live terminal modes like
    /// bracketed paste `?2004h`).
    pub fn read_tail_live(&self, max_bytes: usize) -> Result<Vec<u8>> {
        let raw = self.read_tail(max_bytes)?;
        Ok(sanitize_live_scrollback(&raw))
    }

    fn rotate(&mut self) -> Result<()> {
        let _ = self.active_file.flush();
        let next_slot = 1 - self.active_slot;
        let next_generation = self.active_generation.saturating_add(1);
        let header = SegmentHeader {
            generation: next_generation,
            base_offset: self.ring_seq,
        };
        let next_file = create_segment(&self.dir.join(SEGMENT_NAMES[next_slot]), header)?;
        self.older_len = self.active_len;
        self.active_slot = next_slot;
        self.active_file = next_file;
        self.active_generation = next_generation;
        self.active_len = 0;
        Ok(())
    }

    /// Resets the older segment when a single write will overwrite the entire ring.
    fn rotate_fresh(&mut self) -> Result<()> {
        self.rotate()?;
        self.older_len = 0;
        Ok(())
    }
}

fn probe_segment(path: &Path, segment_bytes: u64) -> Result<Option<SegmentMeta>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let file_len = file.metadata()?.len();
    if file_len < HEADER_LEN {
        return Ok(None);
    }
    let mut header_buf = [0u8; 24];
    file.read_exact(&mut header_buf)?;
    let Some(header) = SegmentHeader::decode(&header_buf) else {
        return Ok(None);
    };
    let payload_len = (file_len - HEADER_LEN).min(segment_bytes);
    Ok(Some(SegmentMeta {
        generation: header.generation,
        base_offset: header.base_offset,
        payload_len,
    }))
}

fn create_segment(path: &Path, header: SegmentHeader) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(&header.encode())?;
    Ok(file)
}

fn open_rw(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    Ok(options.open(path)?)
}

fn read_segment_slice(path: &Path, offset: u64, len: u64, out: &mut Vec<u8>) -> Result<()> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(HEADER_LEN + offset))?;
    let mut limited = file.take(len);
    limited.read_to_end(out)?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
