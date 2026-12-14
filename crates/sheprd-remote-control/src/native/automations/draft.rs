//! Drafts only target a registered repository. No API for granting approval.
//! Always check the exact bytes again on save, including the revision nonce.
use super::binding::Binding;
use super::{Result, ScriptStatus, Status, Value, changed, digest, invalid, json};
use serde::{Deserialize, Serialize};
use sheprd_automation::{
    Source,
    report::{DraftPlan, ScriptState},
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    repo: String,
    name: String,
    base: Option<String>,
    // A complete Luau draft from an agent or a custom edit.
    source: Option<String>,
    // A structured notification or agent task.
    task: String,
    agent: String,
    kind: String,
    value: String,
    days: String,
    zone: String,
    #[serde(default)]
    reuse: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) binding: Option<Binding>,
}

impl Draft {
    pub(super) fn validate(&self, state: &super::Shared, status: &Status) -> Result<()> {
        if let Some(binding) = &self.binding {
            binding.validate(state, status, &self.repo, &self.agent)?;
        }
        Ok(())
    }
}
pub(super) fn watch_binding(script: &ScriptStatus) -> Option<Binding> {
    let source = Source::read(&script.path).ok()?;
    if source.hash != script.hash {
        return None;
    }
    template(script, unmarked(&source.text))?
        .binding
        .filter(|b| b.watch.is_some())
}

const MARKER: &str = "-- Mobile revision ";
fn unmarked(source: &str) -> &str {
    source
        .split_once('\n')
        .filter(|(head, _)| {
            head.strip_prefix(MARKER)
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        })
        .map_or(source, |(_, body)| body)
}
pub(super) fn editable(script: &ScriptStatus) -> Option<String> {
    if script.repo.is_none()
        || !matches!(
            script.state,
            ScriptState::Active | ScriptState::Paused | ScriptState::Disabled
        )
    {
        return None;
    }
    let source = Source::read(&script.path).ok()?;
    (source.hash == script.hash).then(|| unmarked(&source.text).to_owned())
}

fn quote(input: &str) -> Result<String> {
    if input
        .chars()
        .any(|c| c.is_control() && c != '\n' || sheprd_automation::invisible(c))
    {
        return Err(invalid("Remove invisible or control characters."));
    }
    serde_json::to_string(input).map_err(|_| invalid("Invalid string."))
}

// Reopen the form only when it would reproduce the complete source. A
// desktop edit, including any added step, always opens in source mode.
const SETTINGS: &str = "-- Mobile form v1 ";
pub(super) fn template(script: &ScriptStatus, source: &str) -> Option<Draft> {
    let mut lines = source.lines();
    let fields = lines.next()?.strip_prefix(SETTINGS)?;
    let binding = lines
        .next()
        .and_then(|line| line.strip_prefix("-- Destination "))
        .and_then(|json| serde_json::from_str(json).ok());
    let (task, agent, kind, value, days, zone, reuse) = serde_json::from_str(fields).ok()?;
    let draft = Draft {
        repo: script.repo.clone()?,
        name: script.name.clone(),
        base: Some(script.hash.clone()),
        source: None,
        task,
        agent,
        kind,
        value,
        days,
        zone,
        reuse,
        binding,
    };
    (generate(&draft).ok()? == source).then_some(draft)
}

fn generate(draft: &Draft) -> Result<String> {
    if let Some(text) = &draft.source {
        return Ok(unmarked(text).to_owned());
    }
    if draft.task.trim().is_empty() {
        return Err(invalid("Describe the task."));
    }
    let task = quote(draft.task.trim())?;
    let agent = match draft.agent.as_str() {
        "notify" => false,
        "codex" | "claude" => true,
        // No harness is launched when a validated native conversation is
        // selected. The session fingerprint pins the actual provider.
        _ if draft
            .binding
            .as_ref()
            .is_some_and(|b| b.chat.is_some() && b.watch.is_some()) =>
        {
            true
        }
        _ => return Err(invalid("Choose a supported agent.")),
    };
    let zone = if draft.zone.trim().is_empty() {
        String::new()
    } else {
        format!("tz = {}, ", quote(draft.zone.trim())?)
    };
    let value = quote(draft.value.trim())?;
    if draft.binding.is_some()
        && (!agent
            || draft.reuse
            || !matches!(draft.kind.as_str(), "at" | "cron" | "every" | "manual"))
    {
        return Err(invalid(
            "Select an agent and a time, interval, cron or manual trigger.",
        ));
    }
    let scope = if agent && draft.binding.is_none() {
        "for_each = \"space\", "
    } else {
        ""
    };
    let trigger = match draft.kind.as_str() {
        "manual" => format!("manual({{ {scope}}}, "),
        "at" => format!(
            "at({value}, {{ {scope}{zone}days = {} }}, ",
            quote(&draft.days)?
        ),
        "every" => format!("every({value}, {{ {scope}}}, "),
        "cron" => format!("cron({value}, {{ {scope}{zone}}}, "),
        "commit" | "push" => format!(
            "on_commit({{ on = \"{}\", debounce = {value} }}, ",
            draft.kind
        ),
        "pr" if !agent => format!("on_pr({{ on = {value}, prs = \"with_agent\" }}, "),
        "pr" => {
            return Err(invalid(
                "Use Notify for PR events or provide a custom Luau plan targeting the PR agent.",
            ));
        }
        _ => return Err(invalid("Unknown trigger.")),
    };
    let mut marker = String::new();
    let (agents, tokens, step) = if let Some(b) = &draft.binding {
        let json = serde_json::to_string(b).map_err(|_| changed())?;
        marker = format!("-- Destination {json}\n");
        let mut args = format!(
            "cwd = {}, branch = {}, workspace = {}, harness = {}, prompt = {task}",
            quote(&b.cwd)?,
            quote(&b.branch)?,
            quote(&b.workspace)?,
            quote(&draft.agent)?
        );
        if let Some(chat) = &b.chat {
            args.push_str(&format!(", chat = {}", quote(chat)?));
        }
        if let Some(w) = &b.watch {
            let id = b
                .chat
                .as_deref()
                .and_then(|s| s.get(..16))
                .ok_or_else(changed)?;
            if !w.valid()
                || draft.name != format!("watch-{id}-{}", w.number)
                || draft.kind != "every"
                || draft.value != "1m"
            {
                return Err(invalid("Invalid PR watch destination or events."));
            }
            args.push_str(&format!(
                ", watch = {}",
                quote(&serde_json::to_string(w).map_err(|_| changed())?)?
            ));
        }
        (1, 500_000, format!("chat_task {{ {args} }}"))
    } else if agent {
        (
            1,
            500_000,
            format!(
                "agent {{ harness = \"{}\", mode = \"chat\", space = fire.space.id, cwd = fire.space.path, reuse = {}, prompt = {task} }}",
                draft.agent, draft.reuse
            ),
        )
    } else {
        (0, 0, format!("notify({task})"))
    };
    let fields = serde_json::to_string(&(
        &draft.task,
        &draft.agent,
        &draft.kind,
        &draft.value,
        &draft.days,
        &draft.zone,
        draft.reuse,
    ))
    .map_err(|_| invalid("Invalid settings."))?;
    Ok(format!(
        "{SETTINGS}{fields}\n{marker}sheprd.caps {{ agents_per_run = {agents}, tokens_per_day = {tokens}, wall_time = \"30m\" }}\n\nsheprd.{trigger}function(fire)\n  {step}\nend)\n"
    ))
}

fn destination(status: &Status, draft: &Draft, create: bool) -> Result<PathBuf> {
    let name = &draft.name;
    if name.is_empty()
        || name.len() > 80
        || name.starts_with('-')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(invalid(
            "Use 1–80 letters, numbers, hyphens or underscores for the filename.",
        ));
    }
    let repo = status
        .repos
        .iter()
        .find(|p| **p == draft.repo)
        .ok_or_else(changed)?;
    let mut dir = Path::new(repo).to_owned();
    if !dir.is_absolute() || dir.canonicalize().ok().as_ref() != Some(&dir) {
        return Err(changed());
    }
    for part in [".herdr", "automations"] {
        dir.push(part);
        match dir.symlink_metadata() {
            Ok(info) if info.is_dir() && dir.canonicalize().ok().as_ref() == Some(&dir) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if create {
                    fs::create_dir(&dir)
                        .map_err(|_| invalid("Cannot create the automations folder."))?;
                }
            }
            _ => return Err(invalid("Use a regular repository automations directory.")),
        }
    }
    let path = dir.join(format!("{name}.luau"));
    match &draft.base {
        Some(hash) => {
            let script = status
                .scripts
                .iter()
                .find(|s| {
                    Path::new(&s.path) == path && s.hash == *hash && s.repo.as_ref() == Some(repo)
                })
                .ok_or_else(changed)?;
            if script.running.is_some()
                || !path.symlink_metadata().is_ok_and(|m| m.is_file())
                || editable(script).is_none()
            {
                return Err(changed());
            }
        }
        None if path.symlink_metadata().is_ok()
            || status.scripts.iter().any(|s| Path::new(&s.path) == path) =>
        {
            return Err(invalid("That filename is already taken."));
        }
        None => (),
    }
    Ok(path)
}

pub(super) fn check(status: &Status, draft: &Draft, reviewed: Option<&str>) -> Result<Value> {
    check_with(status, draft, reviewed, |source| {
        super::cli_with_input(&["check-draft", &source.name], source.text.as_bytes())
    })
}

pub(super) fn check_with(
    status: &Status,
    draft: &Draft,
    reviewed: Option<&str>,
    check_plan: impl FnOnce(&Source) -> Result<DraftPlan>,
) -> Result<Value> {
    let path = destination(status, draft, false)?;
    let revision = match reviewed {
        Some(token) => token
            .split_once('/')
            .and_then(|(s, _)| uuid::Uuid::parse_str(s).ok())
            .ok_or_else(changed)?,
        None => uuid::Uuid::new_v4(),
    };
    let text = format!("{MARKER}{revision}\n{}", generate(draft)?);
    if text.len() > 64 * 1024 {
        return Err(invalid("Mobile drafts are limited to 64 KiB."));
    }
    let source = Source::new(&draft.name, text);
    let plan = check_plan(&source)?;
    if plan.hash != source.hash {
        return Err(changed());
    }
    if plan.uses_run {
        return Err(invalid(
            "Review scripts that use worktree setup or run commands on desktop.",
        ));
    }
    let plan_text = plan.text;
    if plan_text.len() > 128 * 1024 {
        return Err(invalid("Plan too long to review on mobile. Use desktop."));
    }
    let token = format!(
        "{revision}/{}",
        digest(format!(
            "{}\0{:?}\0{}\0{}",
            path.display(),
            draft.base,
            source.hash,
            plan_text
        ))
    );
    let Some(reviewed) = reviewed else {
        return Ok(
            json!({"reviewed":token,"source":source.text,"hash":source.hash,"plan":plan_text}),
        );
    };
    if token != reviewed {
        return Err(changed());
    }
    let path = destination(status, draft, true)?;
    let parent = path.parent().ok_or_else(changed)?;
    let failed = || invalid("Could not save the automation. Check permissions and refresh.");
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| failed())?;
    file.write_all(source.text.as_bytes())
        .and_then(|()| file.as_file().sync_all())
        .map_err(|_| failed())?;
    if destination(status, draft, false)? != path {
        return Err(changed());
    }
    if draft.base.is_some() {
        file.persist(&path).map_err(|_| failed())?;
    } else {
        file.persist_noclobber(&path).map_err(|_| changed())?;
    }
    Ok(
        json!({"message":"Saved. After the next scan, review and approve on this computer. Nothing was started."}),
    )
}
