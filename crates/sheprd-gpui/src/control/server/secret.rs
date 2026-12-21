//! Local metadata only. Resolve the caller and paired phone on the UI thread,
//! then do all file, keyring and vault work on the background executor.
mod desktop;
#[cfg(test)]
mod tests;

use super::{Watches, in_window, not_found, settings::answer_when_done, socket, window_for, work};
use crate::{
    control::protocol::{
        Call, ErrorCode, Response,
        secret::{Event, Held, Reply, SecretOp},
    },
    remote::Supervisor,
};
use gpui::App;
use serde::Deserialize;
use sheprd_remote_control::control::vault::Target;
use std::{
    fs,
    io::{self, Read as _},
    path::Path,
    time::Duration,
};

pub(super) fn serve(
    call: Call<SecretOp>,
    incoming: socket::Incoming,
    watches: &mut Watches,
    cx: &mut App,
) {
    let Call { caller, mut op } = call;
    if !op.is_valid() {
        return incoming.respond(Response::error(
            ErrorCode::InvalidRequest,
            "Invalid secret name or phone",
        ));
    }
    if let SecretOp::Open { name } = op {
        return incoming.respond(in_window(&caller, cx, |_, _, cx| {
            let view_weak = cx.entity().downgrade();
            let message = match &name {
                Some(name) => format!("Opening Vault in Settings for {name}."),
                None => "Opening Vault in Settings.".into(),
            };
            crate::settings_window::open_vault(view_weak, name, cx);
            Response::done(message)
        }));
    }
    let handle = match window_for(&caller, cx) {
        Ok(handle) => handle,
        Err(response) => return incoming.respond(response),
    };
    let mut folder = None;
    match &mut op {
        SecretOp::List { worktree: true } | SecretOp::Remove { worktree: true, .. } => {
            let result = handle.read_with(cx, |view, _| {
                let found = work::find(view, &caller)?;
                if !crate::browser::scope(&view.endpoints[found.index]).is_local()
                    || found.workspace.cwd.is_empty()
                {
                    return Err(not_found("The caller has no local checkout"));
                }
                Ok(found.workspace.cwd)
            });
            match result {
                Ok(Ok(cwd)) => folder = Some(cwd),
                Ok(Err(response)) => return incoming.respond(response),
                Err(_) => return incoming.respond(not_found("The window closed")),
            }
        }
        SecretOp::Log {
            from: Some(phone), ..
        } => {
            let devices = Supervisor::devices(cx).unwrap_or_default();
            let pairs = devices.iter().map(|d| (d.id.0.as_str(), d.name.as_str()));
            match phone_id(pairs, phone) {
                Ok(id) => *phone = id,
                Err(response) => return incoming.respond(response),
            }
        }
        _ => {}
    }
    let wait = Duration::from_secs(op.wait_seconds());
    let task = cx.background_executor().spawn(async move {
        let result = if matches!(op, SecretOp::Vault) {
            desktop::read()
        } else {
            crate::remote::state_dir()
                .map_err(|_| Response::error(ErrorCode::Failed, "No local daemon state directory"))
                .and_then(|dir| daemon(&dir.join("vault"), op, folder.as_deref()))
        };
        result.map_or_else(|error| error, |reply| Response::Secret { reply })
    });
    answer_when_done(task, wait, incoming, watches, cx);
}

// A lost phone might no longer be paired. Its ID is still usable.
fn phone_id<'a>(
    devices: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    phone: &str,
) -> Result<String, Response> {
    if devices.clone().any(|(id, _)| id == phone) {
        return Ok(phone.to_owned());
    }
    let mut named = devices.filter(|(_, name)| *name == phone);
    match (named.next(), named.next()) {
        (Some((id, _)), None) => Ok(id.to_owned()),
        (None, _) => Ok(phone.to_owned()),
        _ => Err(Response::error(
            ErrorCode::InvalidRequest,
            "Several phones have that name. Use a device ID.",
        )),
    }
}

fn daemon(dir: &Path, op: SecretOp, folder: Option<&str>) -> Result<Reply, Response> {
    match op {
        SecretOp::Log { from, since } => {
            let events = audit(dir, from.as_deref(), since).map_err(|_| {
                Response::error(ErrorCode::Failed, "Cannot read the secret audit log")
            })?;
            Ok(Reply::Log { events })
        }
        SecretOp::List { worktree } | SecretOp::Remove { worktree, .. } => {
            if worktree && folder.is_none() {
                return Err(not_found("The caller has no local checkout"));
            }
            let mut held = ledger(dir)
                .map_err(|_| Response::error(ErrorCode::Failed, "Cannot read the secret ledger"))?;
            if let Some(folder) = folder {
                // Workspace IDs can be reused. Match the actual checkout written.
                held.retain(|item| item.worktree.as_deref() == Some(folder));
            }
            if let SecretOp::Remove { name, .. } = op {
                held.retain(|item| item.name == name);
                if held.is_empty() {
                    return Err(not_found("No matching held copy"));
                }
                return Ok(Reply::ConfirmationRequired { copies: held });
            }
            Ok(Reply::List { held })
        }
        _ => Err(Response::error(
            ErrorCode::InvalidRequest,
            "Unknown daemon secret operation",
        )),
    }
}

// The daemon rotates the audit log at 1 MiB and keeps at most 2,048
// deliveries in its ledger. Bound the file even if it grows during a read.
const AUDIT_LIMIT: u64 = 1024 * 1024;
const LEDGER_LIMIT: u64 = 8 * 1024 * 1024;

fn read_file(path: &Path, limit: u64) -> io::Result<Option<String>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = String::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(text))
}

#[derive(Deserialize)]
struct Ledger {
    held: Vec<Write>,
}

#[derive(Deserialize)]
struct Write {
    device: String,
    name: String,
    workspace: Option<String>,
    worktree: Option<String>,
    dest: String,
    generation: u64,
    written: u64,
}

fn ledger(dir: &Path) -> io::Result<Vec<Held>> {
    // The local daemon currently calls its ledger held.json.
    let text = match read_file(&dir.join("held.json"), LEDGER_LIMIT)? {
        Some(text) => text,
        None => match read_file(&dir.join("ledger.json"), LEDGER_LIMIT)? {
            Some(text) => text,
            None => return Ok(Vec::new()),
        },
    };
    let saved: Ledger = serde_json::from_str(&text)?;
    Ok(saved
        .held
        .into_iter()
        .map(|item| Held {
            name: item.name,
            device: item.device,
            target: item
                .workspace
                .map_or(Target::Computer, |workspace| Target::Workspace {
                    workspace,
                }),
            worktree: item.worktree,
            dest: item.dest,
            generation: item.generation,
            written: item.written,
        })
        .collect())
}

fn audit(dir: &Path, from: Option<&str>, since: Option<u64>) -> io::Result<Vec<Event>> {
    let text = read_file(&dir.join("audit.jsonl"), AUDIT_LIMIT)?.unwrap_or_default();
    let mut events = Vec::new();
    for line in text.lines() {
        let event: Event = serde_json::from_str(line)?;
        if from.is_none_or(|id| event.device == id) && since.is_none_or(|time| event.time >= time) {
            events.push(event);
        }
    }
    Ok(events)
}
