//! Reserve durably before executing, then atomically replace with the outcome.
//! Pending survives host death. Receipt lookup never executes a command.
use super::*;
use std::{fs, io::Write, path::Path};

#[derive(Deserialize, Serialize)]
struct Record {
    request: String,
    result: Option<Reply>,
}

fn file(dir: &Path, scope: &str, id: &str) -> Result<PathBuf> {
    let uuid = uuid::Uuid::parse_str(id).map_err(|_| Error::Invalid)?;
    Ok(dir.join(format!("{scope}-{uuid}")))
}

fn lookup(path: &Path, expected: Option<&str>) -> Result<Reply> {
    let bytes = fs::read(path).map_err(|_| Error::Uncertain)?;
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| Error::Uncertain)?;
    if expected.is_some_and(|v| v != record.request) {
        return Err(Error::Invalid);
    }
    record.result.ok_or(Error::Uncertain)
}
pub(super) fn read(dir: &Path, scope: &str, id: &str) -> Result<Reply> {
    lookup(&file(dir, scope, id)?, None)
}
fn store(dir: &Path, path: &Path, record: &Record) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(record)?)?;
    tmp.as_file().sync_all()?;
    if record.result.is_none() {
        tmp.persist_noclobber(path).map_err(|e| e.error)?;
    } else {
        tmp.persist(path).map_err(|e| e.error)?;
    }
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
pub(super) fn record(
    dir: &Path,
    scope: &str,
    r: &Request,
    write: impl FnOnce() -> Result<Reply>,
) -> Result<Reply> {
    let path = file(dir, scope, &r.id)?;
    let request = digest(serde_json::to_vec(r)?);
    if path.try_exists()? {
        return lookup(&path, Some(&request));
    }
    fs::create_dir_all(dir)?;
    let mut count = 0;
    for entry in fs::read_dir(dir)?.take(4100) {
        let entry = entry?;
        // Snapshots expire after ten minutes, long before receipts can expire.
        if entry
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|age| age.as_secs() > 86400)
        {
            let _ = fs::remove_file(entry.path());
        } else {
            count += 1
        }
    }
    if count >= 4096 {
        return Err(Error::Limit);
    }
    let mut record = Record {
        request,
        result: None,
    };
    store(dir, &path, &record).map_err(|_| Error::Uncertain)?;
    let result = write().unwrap_or_else(Reply::failure);
    record.result = Some(result);
    store(dir, &path, &record).map_err(|_| Error::Uncertain)?;
    record.result.ok_or(Error::Uncertain)
}
