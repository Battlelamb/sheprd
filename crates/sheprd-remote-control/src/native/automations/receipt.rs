//! Reserve the intent before the CLI sees it. A crash between enqueue and
//! acknowledgement must leave an unknown outcome, never an automatic retry.
use super::{Body, Result, StatusCode, Value, changed, digest, error, json};
use std::{fs, io::Write, path::Path, sync::Mutex, time::Duration};

static DISPATCH: Mutex<()> = Mutex::new(());
const RETAIN: Duration = Duration::from_secs(86400 * 7);

pub(super) fn once(
    dir: &Path,
    device: &str,
    body: &Body,
    send: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let busy = || {
        error(
            StatusCode::CONFLICT,
            "Another automation change is pending. Check history before trying again.",
        )
    };
    let _guard = DISPATCH.try_lock().map_err(|_| busy())?;
    let failed = |_: std::io::Error| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Cannot confirm submission. Check the computer before trying again.",
        )
    };
    fs::create_dir_all(dir).map_err(failed)?;
    let path = dir.join(digest(format!("{device}/{}", body.id)));
    let hash = digest(serde_json::to_vec(body).map_err(|_| changed())?);
    if path.try_exists().map_err(failed)? {
        let contents = fs::read_to_string(path).map_err(failed)?;
        let (stored, message) = contents.split_once('\n').ok_or_else(changed)?;
        if stored != hash {
            return Err(changed());
        }
        if message.is_empty() {
            return Err(error(
                StatusCode::CONFLICT,
                "Previous result uncertain. Check the host. Nothing was resubmitted.",
            ));
        }
        return Ok(json!({"message":message}));
    }
    let mut count = 0;
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        if entry
            .metadata()
            .map_err(failed)?
            .modified()
            .map_err(failed)?
            .elapsed()
            .is_ok_and(|age| age > RETAIN)
        {
            fs::remove_file(entry.path()).map_err(failed)?;
        } else {
            count += 1;
        }
        if count >= 4096 {
            return Err(error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many automation requests this week.",
            ));
        }
    }
    let mut pending = fs::File::create_new(&path).map_err(failed)?;
    writeln!(pending, "{hash}")
        .and_then(|()| pending.sync_all())
        .map_err(failed)?;
    let answer = send()?;
    if let Some(message) = answer["message"].as_str() {
        pending
            .write_all(message.as_bytes())
            .and_then(|()| pending.sync_all())
            .map_err(failed)?;
    }
    Ok(answer)
}
