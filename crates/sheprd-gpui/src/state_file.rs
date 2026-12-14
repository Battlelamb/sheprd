//! Small app-owned JSON state files. Reads are bounded, writes replace the
//! file atomically, and the latest value is saved on a worker so a change made
//! on the UI thread never waits for the disk.
use serde::Serialize;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

/// The file's bytes, or `None` when it does not exist yet.
pub(crate) fn read(path: &Path, limit: u64) -> crate::Result<Option<Vec<u8>>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(crate::Error::StateFileSize {
            path: path.to_owned(),
            limit,
        });
    }
    Ok(Some(bytes))
}

/// Replaces the file at `path` with `value`. A secondary app saves nothing:
/// the primary owns these files, and a save here would overwrite its
/// changes with this app's older copy (see [`crate::instance`]).
pub(crate) fn write<T: Serialize + ?Sized>(path: &Path, value: &T) -> crate::Result<()> {
    if crate::instance::is_secondary() {
        tracing::debug!(path = %path.display(), "Not saved by a secondary app");
        return Ok(());
    }
    replace(path, value)
}

/// Replaces the file at `path` with `value`, from either app. Only for an
/// edit made against the file as it is now, such as taking one entry out,
/// which cannot undo the primary's changes.
pub(crate) fn replace<T: Serialize + ?Sized>(path: &Path, value: &T) -> crate::Result<()> {
    let parent = path.parent().ok_or(crate::Error::MissingStateRoot)?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    // Buffered: the serializer writes each escape and punctuation mark on its
    // own, which unbuffered is a system call apiece.
    let mut buffer = io::BufWriter::new(&mut file);
    serde_json::to_writer(&mut buffer, value)?;
    buffer.write_all(b"\n")?;
    buffer.flush()?;
    drop(buffer);
    // No fsync: on macOS it is F_FULLFSYNC, which can outlast GPUI's 100 ms
    // quit budget. The rename still replaces the file atomically, and a file
    // torn by power loss is rejected on load in favor of the defaults.
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Saves the most recent value handed to it. Values replaced before the
/// worker reads them are never written.
pub(crate) struct Writer<T> {
    pending: Arc<Mutex<Option<(u64, T)>>>,
    wake: mpsc::SyncSender<()>,
    worker: JoinHandle<()>,
    /// The number of the latest value handed to [`Self::save`].
    handed: AtomicU64,
    /// The number of the latest value the worker wrote, or failed to.
    outcome: Arc<Outcome>,
}

/// What became of the values a [`Writer`] was handed.
#[derive(Default)]
struct Outcome {
    written: AtomicU64,
    failed: AtomicU64,
}

/// Where the latest value handed to a [`Writer`] stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Written {
    /// The worker has not finished with it yet.
    Pending,
    /// It is on disk.
    Saved,
    /// Writing it failed.
    Failed,
}

impl<T: Serialize + Send + 'static> Writer<T> {
    pub(crate) fn start(name: &str, path: PathBuf) -> io::Result<Self> {
        let pending = Arc::new(Mutex::new(None::<(u64, T)>));
        let mailbox = pending.clone();
        let outcome = Arc::new(Outcome::default());
        let told = outcome.clone();
        let (wake, receiver) = mpsc::sync_channel(1);
        let label = name.to_owned();
        let worker = thread::Builder::new().name(name.into()).spawn(move || {
            for () in receiver {
                let snapshot = mailbox.lock().ok().and_then(|mut pending| pending.take());
                if let Some((number, snapshot)) = snapshot {
                    match write(&path, &snapshot) {
                        Ok(()) => told.written.store(number, Ordering::Release),
                        Err(error) => {
                            told.failed.store(number, Ordering::Release);
                            tracing::warn!(%error, file = label, "Cannot save state");
                        }
                    }
                }
            }
        })?;
        Ok(Self {
            pending,
            wake,
            worker,
            handed: AtomicU64::new(0),
            outcome,
        })
    }

    pub(crate) fn save(&self, value: T) {
        let number = self.handed.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some((number, value));
        }
        // A full wake queue already guarantees that the latest value is read.
        let _ = self.wake.try_send(());
    }

    /// Where the latest value handed to [`Self::save`] stands; a writer
    /// handed nothing yet has nothing pending.
    pub(crate) fn written(&self) -> Written {
        let handed = self.handed.load(Ordering::Acquire);
        if self.outcome.failed.load(Ordering::Acquire) == handed && handed != 0 {
            Written::Failed
        } else if self.outcome.written.load(Ordering::Acquire) == handed {
            Written::Saved
        } else {
            Written::Pending
        }
    }

    /// Writes whatever is still pending, then stops the worker. Blocks, so
    /// callers run it off the UI thread.
    pub(crate) fn finish(self) {
        drop(self.wake);
        if self.worker.join().is_err() {
            tracing::warn!("State writer panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn missing_files_are_empty_and_oversized_files_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        assert!(read(&path, 8).unwrap().is_none());
        fs::write(&path, b"123456789").unwrap();
        assert!(matches!(
            read(&path, 8),
            Err(crate::Error::StateFileSize { limit: 8, .. })
        ));
        assert_eq!(read(&path, 9).unwrap().unwrap(), b"123456789");
    }

    #[test]
    fn the_latest_value_is_written_before_finish_returns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/state.json");
        let writer = Writer::start("state-test", path.clone()).unwrap();
        writer.save(vec![1]);
        writer.save(vec![2, 3]);
        writer.finish();
        let bytes = read(&path, 1024).unwrap().unwrap();
        assert_eq!(serde_json::from_slice::<Vec<i32>>(&bytes).unwrap(), [2, 3]);
    }

    fn settled(writer: &Writer<Vec<i32>>) -> Written {
        for _ in 0..500 {
            match writer.written() {
                Written::Pending => thread::sleep(std::time::Duration::from_millis(5)),
                done => return done,
            }
        }
        Written::Pending
    }

    #[test]
    fn the_writer_says_whether_the_latest_value_reached_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let writer = Writer::start("state-test", dir.path().join("state.json")).unwrap();
        assert_eq!(writer.written(), Written::Saved);
        writer.save(vec![1]);
        assert_eq!(settled(&writer), Written::Saved);

        // A file where its folder should be cannot be written under.
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, b"x").unwrap();
        let writer = Writer::start("state-test", blocker.join("state.json")).unwrap();
        writer.save(vec![1]);
        assert_eq!(settled(&writer), Written::Failed);
    }
}
