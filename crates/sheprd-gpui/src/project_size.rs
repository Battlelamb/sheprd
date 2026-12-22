//! A checkout's size, for the Details pane's weight pill.
//!
//! Measuring a project can walk tens of gigabytes, so the scan runs on a
//! worker thread and the answer is cached per path. The UI thread only reads
//! the last known value; a path seen for the first time reports `None` until
//! its scan finishes.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How long a measured size stays good before another scan starts.
const FRESH: Duration = Duration::from_secs(120);
/// How long a path stays wanted after the UI last asked for it. The sidebar
/// refreshes every couple of seconds, so a scan stops shortly after the pane
/// hides or focus moves away; two windows asking for different paths both
/// keep their scans.
const WANT_GRACE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Entry {
    bytes: Option<u64>,
    checked: Option<Instant>,
    scanning: bool,
}

static SIZES: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();
static SCAN_ACTIVE: AtomicBool = AtomicBool::new(false);
/// The checkouts the UI asked about recently: a scan for a path no window
/// asks about anymore stops.
static WANTED: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();

fn sizes() -> &'static Mutex<HashMap<PathBuf, Entry>> {
    SIZES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn wanted() -> &'static Mutex<HashMap<PathBuf, Instant>> {
    WANTED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Whether the UI asked for `root` within the grace period.
fn still_wanted(root: &Path) -> bool {
    wanted().lock().is_ok_and(|wanted| {
        wanted
            .get(root)
            .is_some_and(|asked| asked.elapsed() <= WANT_GRACE)
    })
}

/// The last known size of `path` in bytes. Starts a background scan when no
/// measurement is fresh; never blocks the caller.
pub(crate) fn of(path: &Path) -> Option<u64> {
    let now = Instant::now();
    if let Ok(mut wanted) = wanted().lock() {
        wanted.retain(|_, asked| now.duration_since(*asked) <= WANT_GRACE);
        wanted.insert(path.to_owned(), now);
    }
    let mut cache = sizes().lock().ok()?;
    let entry = cache.entry(path.to_owned()).or_default();
    if entry
        .checked
        .is_some_and(|checked| now.duration_since(checked) < FRESH)
    {
        return entry.bytes;
    }
    let bytes = entry.bytes;
    if entry.scanning || SCAN_ACTIVE.swap(true, Ordering::AcqRel) {
        return bytes;
    }
    entry.scanning = true;
    let scanned = path.to_owned();
    let spawned = std::thread::Builder::new()
        .name("sheprd-project-size".into())
        .spawn(move || {
            let bytes = scan_until(&scanned, || still_wanted(&scanned));
            if let Ok(mut cache) = sizes().lock()
                && let Some(entry) = cache.get_mut(&scanned)
            {
                entry.scanning = false;
                // A scan the UI no longer needs keeps the older answer.
                if still_wanted(&scanned) {
                    entry.bytes = bytes;
                    entry.checked = Some(Instant::now());
                }
            }
            SCAN_ACTIVE.store(false, Ordering::Release);
        })
        .is_ok();
    if !spawned {
        entry.scanning = false;
        SCAN_ACTIVE.store(false, Ordering::Release);
    }
    bytes
}

/// Every regular file under `root`, without following symlinks. Unreadable
/// entries are skipped rather than failing the whole measurement.
#[cfg(test)]
fn scan(root: &Path) -> Option<u64> {
    scan_until(root, || true)
}

/// `scan`, stopping as soon as `keep_going` says the answer is no longer
/// needed. A stopped scan has no size, so it never passes for a measured one.
fn scan_until(root: &Path, keep_going: impl Fn() -> bool) -> Option<u64> {
    let meta = fs::symlink_metadata(root).ok()?;
    if !meta.is_dir() {
        return None;
    }
    let mut total = 0u64;
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        if !keep_going() {
            return None;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                pending.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_nested_files_without_following_symlinks() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let nested = root.path().join("nested");
        fs::create_dir(&nested)?;
        fs::write(root.path().join("a"), b"12345")?;
        fs::write(nested.join("b"), b"1234567")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&nested, root.path().join("link"))?;
        assert_eq!(scan(root.path()), Some(12));
        Ok(())
    }

    #[test]
    fn a_missing_root_has_no_size() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        assert_eq!(scan(&root.path().join("absent")), None);
        Ok(())
    }

    #[test]
    fn a_superseded_scan_stops_before_walking_the_checkout() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("a"), b"12345")?;
        assert_eq!(scan_until(root.path(), || false), None);
        Ok(())
    }

    #[test]
    fn another_windows_request_keeps_a_scan_wanted() -> anyhow::Result<()> {
        let first = tempfile::tempdir()?;
        let second = tempfile::tempdir()?;
        let _ = of(first.path());
        let _ = of(second.path());
        assert!(still_wanted(first.path()));
        assert!(still_wanted(second.path()));
        Ok(())
    }
}
