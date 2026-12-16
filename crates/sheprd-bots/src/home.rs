//! On-disk bot home management under `~/.config/sheprd/bots/<slug>/`.

use crate::{
    BotConfig, BotSlug, Error, Result, Store, memory_lines::forget_matching_lines,
    model::validate_topic_name,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const CONFIG_LOCK_FILE: &str = ".config.lock";
const MEMORY_LOCK_FILE: &str = ".memory.lock";

const CONFIG_FILE: &str = "bot.toml";
const SOUL_FILE: &str = "SOUL.md";
const MEMORY_FILE: &str = "MEMORY.md";
const STORE_FILE: &str = "items.sqlite3";
const MEMORY_DIR: &str = "memory";
const ARCHIVE_FILE: &str = "archive.md";
const JOURNAL_DIR: &str = "journal";
const HISTORY_DIR: &str = "history";
const SKILLS_DIR: &str = "skills";
const MAX_SNAPSHOTS: usize = 30;
const MAX_TEXT_BYTES: usize = 256 * 1024;

/// Default root directory for coordinator bots: `~/.config/sheprd/bots`
/// (respecting `XDG_CONFIG_HOME` when set on Unix).
pub fn default_bots_root() -> Result<PathBuf> {
    #[cfg(unix)]
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Ok(PathBuf::from(xdg).join("sheprd").join("bots"));
    }
    let home = std::env::home_dir().ok_or(Error::NoHomeDir)?;
    Ok(home.join(".config").join("sheprd").join("bots"))
}

/// A single coordinator bot's folder on disk.
#[derive(Clone, Debug)]
pub struct BotHome {
    slug: BotSlug,
    root: PathBuf,
}

/// Snapshot metadata for 1-click Undo of memory changes.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemorySnapshot {
    pub id: String,
    pub path: PathBuf,
}

impl BotHome {
    /// Open an existing bot home under [`default_bots_root`].
    pub fn open(slug: BotSlug) -> Result<Self> {
        let root = default_bots_root()?;
        Self::open_in(&root, slug)
    }

    /// Open an existing bot home under `bots_root`.
    pub fn open_in(bots_root: &Path, slug: BotSlug) -> Result<Self> {
        let root = bots_root.join(slug.as_str());
        if !root.is_dir() {
            return Err(Error::NotFound(format!("bot '{}'", slug.as_str())));
        }
        Ok(Self { slug, root })
    }

    /// Create a new bot home under `bots_root` with starter `bot.toml`, `SOUL.md`, `MEMORY.md`,
    /// subdirectories, and an initialized `items.sqlite3`.
    pub fn create_in(bots_root: &Path, config: &BotConfig, soul: Option<&str>) -> Result<Self> {
        let root = bots_root.join(config.slug.as_str());
        if root.exists() {
            return Err(Error::Conflict(format!(
                "bot '{}' already exists",
                config.slug.as_str()
            )));
        }
        create_private_dir(&root)?;
        create_private_dir(&root.join(MEMORY_DIR))?;
        create_private_dir(&root.join(MEMORY_DIR).join(JOURNAL_DIR))?;
        create_private_dir(&root.join(MEMORY_DIR).join(HISTORY_DIR))?;
        create_private_dir(&root.join(SKILLS_DIR))?;

        let home = Self {
            slug: config.slug.clone(),
            root,
        };
        home.write_config(config)?;
        let starter_soul = soul.map(str::to_owned).unwrap_or_else(|| {
            format!(
                "# {}\n\nDescribe who {} is and what it owns here.\n\n## How I work\n\n- Report clearly and ask before irreversible actions.\n\n## Never\n\n- Never store secrets or credentials in memory.\n",
                config.name, config.name
            )
        });
        home.write_soul(&starter_soul)?;
        home.write_memory("")?;
        let _ = home.store()?;
        Ok(home)
    }

    /// List all valid bot homes inside `bots_root`, sorted by slug.
    pub fn list_in(bots_root: &Path) -> Result<Vec<Self>> {
        if !bots_root.exists() {
            return Ok(Vec::new());
        }
        let mut homes = Vec::new();
        for entry in fs::read_dir(bots_root).map_err(|e| Error::io(bots_root, e))? {
            let entry = entry.map_err(|e| Error::io(bots_root, e))?;
            let path = entry.path();
            if !path.is_dir() || !path.join(CONFIG_FILE).is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if let Ok(slug) = BotSlug::parse(&name) {
                homes.push(Self { slug, root: path });
            }
        }
        homes.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(homes)
    }

    /// Remove this bot home directory from disk.
    pub fn delete(self) -> Result<()> {
        fs::remove_dir_all(&self.root).map_err(|e| Error::io(&self.root, e))
    }

    pub fn slug(&self) -> &BotSlug {
        &self.slug
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.root.join(SKILLS_DIR)
    }

    pub fn store_path(&self) -> PathBuf {
        self.root.join(STORE_FILE)
    }

    pub fn store(&self) -> Result<Store> {
        Store::open(&self.store_path())
    }

    pub fn read_config(&self) -> Result<BotConfig> {
        let path = self.root.join(CONFIG_FILE);
        let raw = fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        Ok(toml::from_str(&raw)?)
    }

    pub fn write_config(&self, config: &BotConfig) -> Result<()> {
        let _lock = self.lock_config()?;
        let encoded = toml::to_string_pretty(config)?;
        atomic_write(&self.root.join(CONFIG_FILE), encoded.as_bytes())
    }

    /// Atomically read, mutate, and persist `bot.toml` under an exclusive advisory
    /// file lock so concurrent background ticks never overwrite owner edits.
    pub fn update_config<F>(&self, mutate: F) -> Result<BotConfig>
    where
        F: FnOnce(&mut BotConfig) -> Result<()>,
    {
        let _lock = self.lock_config()?;
        let mut config = self.read_config()?;
        mutate(&mut config)?;
        let encoded = toml::to_string_pretty(&config)?;
        atomic_write(&self.root.join(CONFIG_FILE), encoded.as_bytes())?;
        Ok(config)
    }

    fn lock_config(&self) -> Result<fs::File> {
        self.lock_file(CONFIG_LOCK_FILE)
    }

    fn lock_file(&self, name: &str) -> Result<fs::File> {
        create_private_dir(&self.root)?;
        let lock_path = self.root.join(name);
        let file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| Error::io(&lock_path, e))?;
        file.lock().map_err(|e| Error::io(&lock_path, e))?;
        Ok(file)
    }

    /// Execute `op` while holding the bot's exclusive advisory memory lock
    /// (`.memory.lock`) so dreaming, owner saves, forget, and undo never race.
    pub fn with_memory_lock<T, F>(&self, op: F) -> Result<T>
    where
        F: FnOnce() -> Result<T>,
    {
        let _lock = self.lock_file(MEMORY_LOCK_FILE)?;
        op()
    }

    /// Atomically snapshot `MEMORY.md` (when changed) and write `content` under
    /// the shared memory lock.
    pub fn save_memory_with_snapshot(&self, content: &str, now: i64) -> Result<()> {
        self.with_memory_lock(|| {
            let before = self.read_memory()?;
            if before != content {
                let _ = self.save_memory_snapshot(&before, now)?;
            }
            self.write_memory(content)
        })
    }

    pub fn read_soul(&self) -> Result<String> {
        read_optional_text(&self.root.join(SOUL_FILE))
    }

    pub fn write_soul(&self, content: &str) -> Result<()> {
        if content.len() > MAX_TEXT_BYTES {
            return Err(Error::InvalidInput("SOUL.md exceeds size limit".to_owned()));
        }
        atomic_write(&self.root.join(SOUL_FILE), content.as_bytes())
    }

    pub fn read_memory(&self) -> Result<String> {
        read_optional_text(&self.root.join(MEMORY_FILE))
    }

    pub fn write_memory(&self, content: &str) -> Result<()> {
        if content.len() > MAX_TEXT_BYTES {
            return Err(Error::InvalidInput(
                "MEMORY.md exceeds size limit".to_owned(),
            ));
        }
        atomic_write(&self.root.join(MEMORY_FILE), content.as_bytes())
    }

    /// List all topic files (`memory/<topic>.md`, excluding `archive.md`).
    pub fn list_topics(&self) -> Result<Vec<(String, String)>> {
        let dir = self.root.join(MEMORY_DIR);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
            let entry = entry.map_err(|e| Error::io(&dir, e))?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(stem) = file_name.strip_suffix(".md") else {
                continue;
            };
            if validate_topic_name(stem).is_err() {
                continue;
            }
            let text = read_optional_text(&path)?;
            out.push((stem.to_owned(), text));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    pub fn read_topic(&self, topic: &str) -> Result<String> {
        let name = validate_topic_name(topic)?;
        read_optional_text(&self.root.join(MEMORY_DIR).join(format!("{name}.md")))
    }

    pub fn append_topic(&self, topic: &str, lines: &[String]) -> Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let name = validate_topic_name(topic)?;
        let dir = self.root.join(MEMORY_DIR);
        create_private_dir(&dir)?;
        let path = dir.join(format!("{name}.md"));
        let mut existing = read_optional_text(&path)?;
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        for line in lines {
            existing.push_str(line.trim_end());
            existing.push('\n');
        }
        atomic_write(&path, existing.as_bytes())
    }

    pub fn read_archive(&self) -> Result<String> {
        read_optional_text(&self.root.join(MEMORY_DIR).join(ARCHIVE_FILE))
    }

    pub fn append_archive(&self, lines: &[String]) -> Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let dir = self.root.join(MEMORY_DIR);
        create_private_dir(&dir)?;
        let path = dir.join(ARCHIVE_FILE);
        let mut existing = read_optional_text(&path)?;
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        for line in lines {
            existing.push_str(line.trim_end());
            existing.push('\n');
        }
        atomic_write(&path, existing.as_bytes())
    }

    /// Append a dated line into `memory/journal/<YYYY-MM>.md`.
    pub fn append_journal(&self, year_month: &str, entry: &str) -> Result<()> {
        let dir = self.root.join(MEMORY_DIR).join(JOURNAL_DIR);
        create_private_dir(&dir)?;
        let safe_ym = validate_topic_name(year_month)?;
        let path = dir.join(format!("{safe_ym}.md"));
        let mut existing = read_optional_text(&path)?;
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        existing.push_str(entry.trim_end());
        existing.push('\n');
        atomic_write(&path, existing.as_bytes())
    }

    /// Remove matching lines from `MEMORY.md` and archive them into `memory/archive.md`.
    pub fn forget_memory(&self, query: &str) -> Result<Vec<String>> {
        self.with_memory_lock(|| {
            let current = self.read_memory()?;
            let (updated, removed) = forget_matching_lines(&current, query);
            if removed.is_empty() {
                return Ok(removed);
            }
            self.save_memory_snapshot(&current, now_epoch_secs())?;
            self.write_memory(&updated)?;
            self.append_archive(&removed)?;
            Ok(removed)
        })
    }

    /// Save a pre-mutation `MEMORY.md` snapshot under `memory/history/` for 1-click Undo.
    /// Uses a deterministic per-timestamp sequence number derived from existing
    /// snapshots so snapshots saved within the same second always sort in strict
    /// creation order (callers hold [`Self::with_memory_lock`]).
    pub fn save_memory_snapshot(&self, before: &str, now: i64) -> Result<MemorySnapshot> {
        let dir = self.root.join(MEMORY_DIR).join(HISTORY_DIR);
        create_private_dir(&dir)?;
        let prefix = format!("{:012}-", now.max(0));
        let next_seq = self
            .list_snapshots()?
            .into_iter()
            .filter_map(|s| s.id.strip_prefix(&prefix)?.parse::<u64>().ok())
            .max()
            .map_or(0, |seq| seq.saturating_add(1));
        let id = format!("{prefix}{next_seq:012}");
        let path = dir.join(format!("{id}.md"));
        atomic_write(&path, before.as_bytes())?;
        prune_old_snapshots(&dir)?;
        Ok(MemorySnapshot { id, path })
    }

    /// List snapshots newest first.
    pub fn list_snapshots(&self) -> Result<Vec<MemorySnapshot>> {
        let dir = self.root.join(MEMORY_DIR).join(HISTORY_DIR);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut snaps = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
            let entry = entry.map_err(|e| Error::io(&dir, e))?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(id) = name.strip_suffix(".md") else {
                continue;
            };
            snaps.push(MemorySnapshot {
                id: id.to_owned(),
                path,
            });
        }
        snaps.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(snaps)
    }

    /// Restore `MEMORY.md` from the most recent snapshot and remove that snapshot.
    pub fn undo_last_memory_snapshot(&self) -> Result<String> {
        self.with_memory_lock(|| {
            let snaps = self.list_snapshots()?;
            let latest = snaps
                .first()
                .ok_or_else(|| Error::NotFound("no memory snapshot to undo".to_owned()))?;
            let restored = read_optional_text(&latest.path)?;
            self.write_memory(&restored)?;
            fs::remove_file(&latest.path).map_err(|e| Error::io(&latest.path, e))?;
            Ok(restored)
        })
    }
}

fn prune_old_snapshots(dir: &Path) -> Result<()> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| Error::io(dir, e))?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    while paths.len() > MAX_SNAPSHOTS {
        let oldest = paths.remove(0);
        let _ = fs::remove_file(oldest);
    }
    Ok(())
}

fn read_optional_text(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(Error::io(path, err)),
    }
}

fn create_private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|e| Error::io(path, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::InvalidInput("path has no parent".to_owned()))?;
    create_private_dir(parent)?;
    let tmp = parent.join(format!(".tmp-{}", Uuid::new_v4().simple()));
    {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|e| Error::io(&tmp, e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        file.write_all(bytes).map_err(|e| Error::io(&tmp, e))?;
        file.sync_all().map_err(|e| Error::io(&tmp, e))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        Error::io(path, e)
    })
}

pub(crate) fn now_epoch_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
