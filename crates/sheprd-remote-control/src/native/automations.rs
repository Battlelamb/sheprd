//! Paired phone access to this computer's automation reports. The host CLI
//! remains the only writer of scheduling state. No approval or shell route.
mod binding;
mod draft;
mod receipt;
#[cfg(test)]
mod tests;

use crate::{
    hub::{self, Layout},
    web::{Device, Shared},
};
use axum::{
    Json,
    extract::{Path as Param, Query, State},
    http::StatusCode,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sheprd_automation::{
    Source,
    report::{self, Done, InputKind, RunDetail, RunSummary, ScriptState, ScriptStatus, Status},
};
use sheprd_traces::redact::Redactor;
use std::{path::Path, sync::atomic::AtomicBool, time::Duration};

type Error = (StatusCode, Json<Value>);
type Result<T> = std::result::Result<T, Error>;
type Response = Result<Json<Value>>;

fn error(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"error":message,"message":message})))
}
fn invalid(message: &str) -> Error {
    error(StatusCode::BAD_REQUEST, message)
}
fn changed() -> Error {
    error(
        StatusCode::CONFLICT,
        "The script, approval or target changed. Refresh and review it again.",
    )
}
fn unavailable() -> Error {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Could not read sheprd-automate. Check the installation on this computer.",
    )
}
fn digest(data: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(data.as_ref()))
}

fn enabled() -> Result<()> {
    use sheprd_client::{local_path, settings_files};
    let mut dir = local_path::config_dir().map_err(|_| unavailable())?;
    let base = dir.join("config-gpui.toml");
    if !base.exists()
        && !settings_files::overrides_path(&base).exists()
        && let Some(legacy) = local_path::legacy_config_dir_for(&dir)
    {
        dir = legacy;
    }
    let path = dir.join("config-gpui.toml");
    let mut enabled = true;
    for file in [&path, &settings_files::overrides_path(&path)] {
        if let Some(text) = settings_files::read(file).map_err(|_| unavailable())? {
            let config = text.parse::<toml::Table>().map_err(|_| unavailable())?;
            if let Some(value) = config.get("sidebar").and_then(|s| s.get("automations")) {
                enabled = value.as_bool().unwrap_or(false);
            }
        }
    }
    if !enabled {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Automations are off in this computer’s sidebar settings.",
        ));
    }
    Ok(())
}

// Bound concurrent CLI processes, including when the phone disconnects.
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
async fn worker(
    state: Shared,
    work: impl FnOnce(Shared) -> Result<Value> + Send + 'static,
) -> Response {
    if state.demo {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Automations are unavailable in demo mode.",
        ));
    }
    let permit = SLOTS.try_acquire().map_err(|_| {
        error(
            StatusCode::TOO_MANY_REQUESTS,
            "This computer is busy. Refresh shortly.",
        )
    })?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        enabled()?;
        work(state).map(Json)
    })
    .await
    .map_err(|_| unavailable())?
}

fn cli<T: DeserializeOwned>(args: &[&str]) -> Result<T> {
    cli_with_input(args, &[])
}

fn cli_with_input<T: DeserializeOwned>(args: &[&str], input: &[u8]) -> Result<T> {
    let program = ["sheprd-automate", "herdr-automate"]
        .iter()
        .find_map(|p| hub::locate(&format!("{p}{}", std::env::consts::EXE_SUFFIX)))
        .ok_or_else(unavailable)?;
    let mut command = sheprd_client::new_command(program);
    command.args(args).arg("--json");
    let mut output = Vec::new();
    let limits = sheprd_client::ScriptLimits {
        output: 4 * 1024 * 1024,
        idle: Duration::from_secs(15),
    };
    if sheprd_client::run_script_command(
        command,
        input,
        &mut output,
        limits,
        &AtomicBool::new(false),
    )
    .is_err()
    {
        if let Ok(done) = serde_json::from_slice::<Done>(&output) {
            return Err(error(StatusCode::CONFLICT, &clean(&done.message, 1000)));
        }
        return Err(unavailable());
    }
    serde_json::from_slice(&output).map_err(|_| unavailable())
}

fn status() -> Result<Status> {
    let result: Status = cli(&["status"])?;
    if result.protocol != report::PROTOCOL {
        return Err(error(
            StatusCode::CONFLICT,
            "Update the automation tools on this computer.",
        ));
    }
    Ok(result)
}

fn clean(text: &str, limit: usize) -> String {
    let safe = Redactor::new(None).redact(text);
    let escaped = safe
        .lines()
        .map(sheprd_automation::visible)
        .collect::<Vec<_>>()
        .join("\n");
    escaped[..escaped.floor_char_boundary(limit)].to_owned()
}
fn summary(run: &RunSummary) -> Value {
    json!({
        "id": run.id, "state": run.state, "reason": run.reason,
        "trigger": run.trigger_name.as_deref().map(|name| clean(name, 120)),
        "started": run.started_at, "finished": run.finished_at,
        "tokens": run.tokens, "step": run.current_step,
        "detail": run.detail.as_deref().map(|detail| clean(detail, 1024)),
    })
}

#[derive(Serialize)]
struct Target {
    id: String,
    workspace: String,
    repo: String,
    label: String,
    cwd: String,
    branch: Option<String>,
    chats: Vec<binding::Conversation>,
}
fn targets(layout: &Layout, repos: &[String]) -> Vec<Target> {
    if !layout.connected {
        return Vec::new();
    }
    let roots: Vec<_> = repos
        .iter()
        .filter_map(|repo| {
            let git = gix::open(repo).ok()?;
            Some((repo, git.common_dir().canonicalize().ok()?))
        })
        .collect();
    layout
        .workspaces
        .iter()
        .take(256)
        .filter_map(|ws| {
            let cwd = ws.checkout_folder()?;
            // The scheduler only connects to its primary Herdr session.
            // Stripping another session's prefix could select an unrelated
            // workspace with the same local ID. This also excludes WSL.
            if hub::split_workspace_id(&ws.id).0.is_some() || !Path::new(cwd).is_absolute() {
                return None;
            }
            // Never guess between two open spaces with the same checkout.
            if layout
                .workspaces
                .iter()
                .filter(|w| w.checkout_folder() == Some(cwd))
                .take(2)
                .count()
                != 1
            {
                return None;
            }
            let git = gix::open(cwd).ok()?;
            let common = git.common_dir().canonicalize().ok()?;
            let branch = git.head_name().ok()?.map(|name| name.shorten().to_string());
            let detached = if branch.is_none() {
                Some(git.head_id().ok()?.to_string())
            } else {
                None
            };
            let (repo, _) = roots.iter().find(|(_, dir)| *dir == common)?;
            let id = digest(format!(
                "{}\0{}\0{}\0{}\0{:?}",
                layout.boot,
                ws.id,
                repo,
                cwd,
                (&branch, detached, common)
            ));
            Some(Target {
                id,
                workspace: ws.id.clone(),
                repo: (*repo).clone(),
                label: format!("{} · {}", ws.label, branch.as_deref().unwrap_or("detached")),
                cwd: cwd.to_owned(),
                branch,
                chats: Vec::new(),
            })
        })
        .collect()
}

pub(crate) fn still_current(layout: &Layout, space: &report::ConfirmedSpace) -> bool {
    targets(layout, std::slice::from_ref(&space.repo))
        .iter()
        .any(|target| {
            target.id == space.target
                && target.workspace == space.workspace
                && target.cwd == space.cwd
                && target.branch == space.branch
        })
}

#[derive(Deserialize)]
pub(crate) struct Selection {
    script: Option<String>,
}

pub(crate) async fn inventory(
    State(state): State<Shared>,
    _device: Device,
    Query(query): Query<Selection>,
) -> Response {
    worker(state, move |state| list(state, query)).await
}

fn list(state: Shared, query: Selection) -> Result<Value> {
    let status = status()?;
    let targets = binding::inventory(&state, &status);
    let mut scripts = Vec::new();
    for script in &status.scripts {
        let id = digest(&script.path);
        if query.script.as_ref().is_some_and(|wanted| *wanted != id) {
            continue;
        }
        let mut row = json!({
            "id": id, "name": sheprd_automation::visible(&script.name),
            "repo": script.repo, "hash": script.hash, "state": script.state,
            "reason": script.reason.as_deref().map(|reason| clean(reason, 1024)),
            "caps": script.caps, "tokens": script.tokens_today, "triggers": script.triggers,
            "running": script.running, "last": script.last_run.as_ref().map(summary),
        });
        if script.name.starts_with("watch-") {
            row["binding"] = json!(draft::watch_binding(script));
        }
        if query.script.is_some() {
            let runs: Vec<RunSummary> = cli(&["runs", &script.path])?;
            row["runs"] = Value::Array(runs.iter().map(summary).collect());
            row["plan"] = json!(script.plan);
            row["verified"] = json!(verify_source(script).is_ok());
            if let Some(source) = draft::editable(script) {
                // Earlier clients would ignore a binding inside "template"
                // and re-save a pinned task as a for_each schedule. Let them
                // edit the literal source instead.
                if let Some(form) = draft::template(script, &source) {
                    let field = if form.binding.is_some() {
                        "destinationTemplate"
                    } else {
                        "template"
                    };
                    row[field] = json!(form);
                }
                row["source"] = json!(source);
            }
        }
        scripts.push(row);
    }
    if query.script.is_some() && scripts.is_empty() {
        return Err(changed());
    }
    Ok(json!({
        "scripts": scripts, "targets": targets, "repos": status.repos,
        "running": status.daemon.running, "paused": status.daemon.paused_all,
        "today": status.today.total(), "limit": status.caps.max_tokens_per_day,
        "agents": status.caps.max_agents,
    }))
}

pub(crate) async fn detail(
    State(state): State<Shared>,
    _device: Device,
    Param(id): Param<i64>,
) -> Response {
    worker(state, move |state| run_detail(state, id)).await
}

fn run_detail(state: Shared, id: i64) -> Result<Value> {
    if id <= 0 {
        return Err(invalid("Invalid run."));
    }
    let record: RunDetail = cli(&["runs", "show", &id.to_string()])?;
    let layout = state.hub.layout();
    let steps: Vec<_> = record
        .steps
        .iter()
        .map(|step| {
            let pane = step.pane.as_deref().and_then(|p| {
                let key = match step.terminals {
                    report::Terminals::HerdrCore => state
                        .hub
                        .core_pane_for_address(p.strip_prefix("core:").unwrap_or(p))?,
                    report::Terminals::Tmux => {
                        format!("tmux:{}", p.strip_prefix("tmux:").unwrap_or(p))
                    }
                    report::Terminals::Sheprd => {
                        format!("sheprd:{}", p.strip_prefix("sheprd:").unwrap_or(p))
                    }
                    report::Terminals::Herdr => p.to_owned(),
                };
                destination(&layout, &key, step)
            });
            let tail = &step.log_tail;
            let start = tail.ceil_char_boundary(tail.len().saturating_sub(16 * 1024));
            let sanitized = clean(&tail[start..], 16 * 1024);
            let mut lines = sanitized.lines().rev().take(200).collect::<Vec<_>>();
            lines.reverse();
            json!({
                "position": step.position, "summary": clean(&step.summary, 1024),
                "state": step.state, "exit": step.exit, "log": lines.join("\n"),
                "agent": pane, "had_agent": step.pane.is_some(),
            })
        })
        .collect();
    Ok(json!({"run":summary(&record.run),"steps":steps}))
}

fn destination(layout: &Layout, pane: &str, step: &report::StepRecord) -> Option<Value> {
    if !layout.connected {
        return None;
    }
    let (ws, chat) = if let Some((ws, _)) = layout.chat(pane) {
        (ws, true)
    } else {
        (layout.terminal(pane)?.0, false)
    };
    if step.worktree.as_ref() != Some(&ws.cwd) {
        return None;
    }
    Some(json!({"pane":pane,"chat":chat,"workspace":ws.id}))
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Check {
        draft: draft::Draft,
    },
    Save {
        draft: draft::Draft,
        reviewed: String,
    },
    Run {
        script: String,
        hash: String,
        trigger: usize,
        target: Option<String>,
    },
    Enable {
        script: String,
        hash: String,
    },
    Disable {
        script: String,
        hash: String,
    },
    Pause {
        script: String,
        hash: String,
    },
    Resume {
        script: String,
        hash: String,
    },
    Stop {
        script: String,
        hash: String,
        run: i64,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Body {
    id: uuid::Uuid,
    request: Request,
}

pub(crate) async fn action(
    State(state): State<Shared>,
    Device(device): Device,
    Json(body): Json<Body>,
) -> Response {
    worker(state, move |state| {
        if let Request::Check { draft } = &body.request {
            let report = status()?;
            draft.validate(&state, &report)?;
            return draft::check(&report, draft, None);
        }
        let dir = state.auth().state_dir().join("automation-receipts");
        receipt::once(&dir, &device.0, &body, || {
            let report = status()?;
            if state.auth().devices().get(&device).is_none() {
                return Err(error(
                    StatusCode::FORBIDDEN,
                    "This device no longer has access.",
                ));
            }
            if let Request::Save { draft, .. } = &body.request {
                draft.validate(&state, &report)?;
            }
            dispatch(&report, &state.hub.layout(), &body.request)
        })
    })
    .await
}

fn dispatch(status: &Status, layout: &Layout, request: &Request) -> Result<Value> {
    let (id, hash) = match request {
        Request::Save { draft, reviewed } => return draft::check(status, draft, Some(reviewed)),
        Request::Check { .. } => return Err(invalid("Check before saving.")),
        Request::Run { script, hash, .. }
        | Request::Enable { script, hash }
        | Request::Disable { script, hash }
        | Request::Pause { script, hash }
        | Request::Resume { script, hash }
        | Request::Stop { script, hash, .. } => (script, hash),
    };
    let script = status
        .scripts
        .iter()
        .find(|s| digest(&s.path) == *id && s.hash == *hash)
        .ok_or_else(changed)?;
    let mut args = Vec::<String>::new();
    let path = &script.path;
    if !matches!(request, Request::Stop { .. })
        && Path::new(path).canonicalize().ok().as_deref() != Some(Path::new(path))
    {
        return Err(changed());
    }
    let mut message = "Scheduling updated. Refreshing the host state.";
    match request {
        Request::Stop { run, .. } if script.running == Some(*run) && status.daemon.running => {
            args.extend(["stop".to_owned(), run.to_string()]);
            message = "Stop requested. Check history for the outcome.";
        }
        _ if !status.daemon.running || status.daemon.paused_all => return Err(changed()),
        Request::Enable { .. } if script.state == ScriptState::Disabled => {
            verify_source(script)?;
            args.extend(["enable".to_owned(), path.clone()]);
        }
        Request::Disable { .. }
            if script.state == ScriptState::Active
                || (script.state == ScriptState::Paused
                    && draft::watch_binding(script).is_some()) =>
        {
            args.extend(["disable".to_owned(), path.clone()]);
        }
        Request::Pause { .. } if script.state == ScriptState::Active => {
            args.extend(["pause".to_owned(), path.clone()])
        }
        Request::Resume { .. } if script.state == ScriptState::Paused => {
            verify_source(script)?;
            args.extend(["resume".to_owned(), path.clone()]);
        }
        Request::Run {
            trigger, target, ..
        } if script.state == ScriptState::Active && script.running.is_none() => {
            verify_source(script)?;
            let t = script
                .triggers
                .get(*trigger)
                .filter(|t| t.index == *trigger)
                .ok_or_else(changed)?;
            let selector = t.name.clone().unwrap_or_else(|| (trigger + 1).to_string());
            if script
                .triggers
                .iter()
                .position(|item| item.name.as_ref() == Some(&selector))
                .is_some_and(|n| n != *trigger)
            {
                return Err(changed());
            }
            args.extend([
                "run-now".to_owned(),
                path.clone(),
                "--trigger".to_owned(),
                selector,
            ]);
            match (t.for_each, target) {
                (None, None) => (),
                (Some(InputKind::Space), Some(key)) => {
                    let target = targets(layout, &status.repos)
                        .into_iter()
                        .find(|x| x.id == *key && script.repo.as_ref().is_none_or(|r| r == &x.repo))
                        .ok_or_else(changed)?;
                    let expected = report::ConfirmedSpace {
                        target: target.id,
                        workspace: target.workspace,
                        cwd: target.cwd,
                        repo: target.repo,
                        branch: target.branch,
                        script_hash: script.hash.clone(),
                    };
                    args.extend([
                        "--confirmed-space".to_owned(),
                        serde_json::to_string(&expected).map_err(|_| changed())?,
                    ]);
                }
                _ => {
                    return Err(invalid(
                        "Choose one compatible target. Other inputs require desktop.",
                    ));
                }
            }
            message =
                "Submitted. Check history for a new run. Do not resubmit if the result is unclear.";
        }
        _ => return Err(changed()),
    }
    let done: Done = cli(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    if !done.ok {
        return Err(changed());
    }
    Ok(json!({"message":message}))
}

fn verify_source(script: &ScriptStatus) -> Result<()> {
    if Source::read(&script.path).is_ok_and(|s| s.hash == script.hash) {
        Ok(())
    } else {
        Err(error(
            StatusCode::CONFLICT,
            "The source changed or includes worktree setup commands. Review on desktop.",
        ))
    }
}
