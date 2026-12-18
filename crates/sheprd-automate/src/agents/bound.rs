//! Fixed destinations use the existing approval, run, budget and token
//! accounting paths. There is deliberately no "first agent" fallback.
use super::*;
use crate::{
    commits,
    github::linked::{self, Life, Observation},
};
use serde::{Deserialize, Serialize};
use sheprd_automation::{ChatTask, CommitEvent, Watch};

#[derive(Default, Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
struct Cursor {
    viewer: String,
    head: String,
    reviews: Vec<String>,
    failed: bool,
    passed: bool,
    conflict: bool,
    pending: Changes,
    failures: u8,
    retry: i64,
    review_wakes: u8,
    ended: bool,
}

#[derive(Default, Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
struct Changes {
    failed: bool,
    passed: bool,
    conflict: bool,
    review: bool,
    merged: bool,
}

impl Changes {
    fn message(&self) -> String {
        [
            (self.failed, "check failed"),
            (self.passed, "all checks passed"),
            (self.conflict, "merge conflict"),
            (self.review, "new review"),
            (self.merged, "merged"),
        ]
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect::<Vec<_>>()
        .join(", ")
    }
}

impl Cursor {
    fn observe(&mut self, w: &Watch, o: &Observation) {
        let first = self.head.is_empty();
        let pushed = self.head != o.head;
        if pushed {
            self.pending = Changes::default();
            self.failed = false;
            self.passed = false;
            self.conflict = false;
            self.review_wakes = 0;
        }
        self.failures = 0;
        self.retry = 0;
        self.viewer.clone_from(&o.viewer);
        self.head.clone_from(&o.head);
        if o.life != Life::Open {
            self.pending = Changes {
                merged: !first && w.merged && o.life == Life::Merged,
                ..Changes::default()
            };
            self.ended = true;
            return;
        }
        // Never replay a pre-existing state. A push does make the same
        // outcome on the new commit a new result.
        if !first {
            self.pending.failed |= w.checks && o.failed && !self.failed;
            self.pending.passed |= w.checks && o.passed && !self.passed;
            self.pending.failed &= o.failed;
            self.pending.passed &= o.passed;
            if let Some(conflict) = o.conflict {
                self.pending.conflict =
                    conflict && (self.pending.conflict || (w.conflicts && !self.conflict));
            }
            self.pending.review |=
                w.reviews && o.reviews.iter().any(|id| !self.reviews.contains(id));
        }
        // Pending/unknown CI must not re-arm the same result.
        if o.failed || o.passed || pushed {
            self.failed = o.failed;
            self.passed = o.passed;
        }
        if let Some(value) = o.conflict {
            self.conflict = value
        }
        self.reviews.clone_from(&o.reviews);
    }

    fn fail(&mut self, now: i64) {
        self.failures = self.failures.saturating_add(1);
        self.retry = now + (60_i64 << self.failures.min(5).saturating_sub(1)).min(900);
    }

    fn consume(&mut self) {
        let events = std::mem::take(&mut self.pending);
        self.review_wakes = if events.review && !(events.failed || events.passed || events.conflict)
        {
            self.review_wakes.saturating_add(1)
        } else {
            0
        };
    }
}

fn suspend(ctx: &StepContext<'_>, reason: &str, ended: bool) -> Result<(), Error> {
    let mut switch = ctx.store.switch(ctx.script_path)?;
    if !switch.disabled {
        switch.paused = !ended;
        switch.disabled = ended;
        switch.reason = Some(reason.to_owned());
        ctx.store.set_switch(ctx.script_path, &switch)?;
    }
    Ok(())
}

fn changed(ctx: &StepContext<'_>) -> Outcome {
    suspend(
        ctx,
        "Workspace, chat or PR changed. Review the destination before resuming.",
        false,
    )?;
    Err(Error::BoundTarget)
}

fn quiet(log: &Path, line: &str) -> Outcome {
    note(log, line);
    Ok(StepResult {
        ok: true,
        log_tail: line.into(),
        ..StepResult::default()
    })
}

fn enabled(ctx: &StepContext<'_>, hash: &str) -> Result<bool, Error> {
    let sw = ctx.store.switch(ctx.script_path)?;
    Ok(!sw.paused
        && !sw.disabled
        && !ctx.store.paused_all()?
        && ctx.store.approved_hash(ctx.script_path)?.as_deref() == Some(hash)
        && sheprd_automation::Source::read(ctx.script_path)
            .is_ok_and(|s| s.hash == ctx.source_hash)
        && !ctx.stop.load(std::sync::atomic::Ordering::Relaxed))
}

// A selected native conversation proves the checkout is open via its
// live terminal. For a new chat require a live workspace before launching.
fn workspace_open(drive: &Drive, task: &ChatTask) -> Result<bool, Error> {
    let cwd = Path::new(&task.cwd);
    Ok(match drive {
        Drive::Herdr(herdr) => {
            herdr.ensure_server()?;
            herdr
                .list_workspaces()?
                .iter()
                .any(|ws| ws.id == task.workspace && ws.path.as_deref().map(Path::new) == Some(cwd))
        }
        Drive::HerdrCore(core) => core.terminals()?.iter().any(|t| {
            t.state == sheprd_core_client::wire::TerminalState::Live && Path::new(&t.cwd) == cwd
        }),
        Drive::Tmux(tmux) => tmux
            .terminals()?
            .iter()
            .any(|t| crate::tmux::live(t) && t.cwd.as_deref() == Some(cwd)),
        Drive::Sheprd(sheprd) => sheprd
            .terminals()?
            .iter()
            .any(|t| crate::sheprd::live(t) && t.cwd.as_deref() == Some(cwd)),
    })
}

pub(crate) fn execute(
    ctx: &StepContext<'_>,
    log: &Path,
    position: u32,
    task: &ChatTask,
    until: Until<'_>,
) -> Outcome {
    let repo = ctx.repo.ok_or(Error::NoRepository)?;
    let path = ctx.script_path;
    let run = ctx
        .store
        .run(ctx.run)?
        .ok_or(crate::Error::NoRun(ctx.run))?;
    if !enabled(ctx, &run.hash)? {
        return quiet(log, "Scheduling stopped");
    }
    let cwd = Path::new(&task.cwd);
    let common = git_common_dir(cwd);
    if common.is_none()
        || common != git_common_dir(repo)
        || git_branch(cwd).as_ref() != Some(&task.branch)
    {
        return changed(ctx);
    }
    let Some(binding) = &task.chat else {
        if task.watch.is_some() || !workspace_open(ctx.drive, task)? {
            return changed(ctx);
        }
        if !enabled(ctx, &run.hash)? {
            return quiet(log, "Scheduling stopped");
        }
        ctx.reserved
            .set(Some((ctx.reserve_agent)().map_err(Error::Budget)?));
        return execute_agent(
            ctx,
            log,
            &LaunchAgent {
                position,
                harness: &task.harness,
                mode: AgentMode::Chat,
                prompt: &task.prompt,
                follow_ups: &[],
                worktree: None,
                base: None,
                space: Some(&task.workspace),
                cwd: Some(&task.cwd),
                wait: None,
                reuse: false,
                read_only: false,
            },
            until,
        );
    };
    let key = format!("{}:{}:{}", run.hash, run.trigger, position);
    let mut previous = ctx.store.linked_cursor(path, &key)?;
    let mut cursor = previous
        .as_ref()
        .map(|s| serde_json::from_str::<Cursor>(s))
        .transpose()
        .map_err(crate::Error::from)?
        .unwrap_or_default();
    let mut save = |cursor: &Cursor| -> Result<(), Error> {
        let json = serde_json::to_string(cursor).map_err(crate::Error::from)?;
        if !ctx
            .store
            .save_linked_cursor(path, &key, previous.as_deref(), &json, (ctx.now)())?
        {
            return Err(Error::WatchReset);
        }
        previous = Some(json);
        Ok(())
    };
    if cursor.retry > (ctx.now)() {
        return quiet(log, &format!("Read deferred until {}", cursor.retry));
    }
    let open = discovery::discover_in(ctx.drive, until, Some(cwd))?;
    let mut target = None;
    for agent in &open {
        let Some(endpoint) = &agent.chat_endpoint else {
            continue;
        };
        if !task.matches_endpoint(endpoint)
            || agent.cwd.as_deref() != Some(cwd)
            || agent.branch.as_ref() != Some(&task.branch)
            || (matches!(ctx.drive, Drive::Herdr(_))
                && agent.space_id.as_ref() != Some(&task.workspace))
        {
            continue;
        }
        if let Ok(state) = chat::inspect(endpoint, until)
            && state.binding.as_ref() == Some(binding)
        {
            if !state.agent.eq_ignore_ascii_case(&task.harness)
                || target.is_some()
                || matches!(
                    state.status,
                    sheprd_chat_protocol::Status::Exited {
                        restarts: false,
                        ..
                    } | sheprd_chat_protocol::Status::Failed { .. }
                )
            {
                return changed(ctx);
            }
            target = Some((agent, endpoint, state));
        }
    }
    let Some((agent, endpoint, state)) = target else {
        return changed(ctx);
    };
    let mut prompt = task.prompt.clone();
    let mut summary = "Prompted selected chat".to_owned();
    if let Some(w) = &task.watch {
        if cursor.ended && !cursor.pending.merged {
            suspend(ctx, "Watch ended", true)?;
            return quiet(log, "Watch ended");
        }
        let read = || linked::read(cwd, ctx.gh, w, &task.branch, until);
        let mut observation = read();
        // First read discovers events. Read again immediately before claiming
        // delivery, including while draining a previously busy chat.
        for attempt in 0..2 {
            let current = match observation {
                Ok(Some(o)) => o,
                Ok(None) => return changed(ctx),
                Err(github::Error::Stopped) => return Err(Error::GitHub(github::Error::Stopped)),
                Err(_) => {
                    cursor.fail((ctx.now)());
                    save(&cursor)?;
                    if cursor.failures >= 8 {
                        suspend(
                            ctx,
                            "Eight failed GitHub reads. Check access and resume.",
                            false,
                        )?
                    }
                    return quiet(
                        log,
                        &format!(
                            "GitHub unavailable. Read {} failed. Retry after {}",
                            cursor.failures, cursor.retry
                        ),
                    );
                }
            };
            if !cursor.viewer.is_empty() && cursor.viewer != current.viewer {
                return changed(ctx);
            }
            if cursor.ended && current.life != Life::Merged {
                return changed(ctx);
            }
            cursor.observe(w, &current);
            save(&cursor)?;
            if cursor.pending == Changes::default() {
                if cursor.ended {
                    suspend(ctx, "Pull request merged or closed", true)?;
                    return quiet(log, "Watch ended");
                }
                return quiet(log, "Watching · no new events");
            }
            if cursor.pending.conflict && current.conflict.is_none() {
                return quiet(log, "Waiting for GitHub to confirm the conflict");
            }
            if !state.is_idle() || state.queued {
                return quiet(
                    log,
                    &format!("Waiting for idle chat · {}", cursor.pending.message()),
                );
            }
            if attempt == 1 {
                break;
            }
            observation = read();
        }
        if !cursor.ended
            && !commits::head(cwd, CommitEvent::Commit).is_some_and(|head| head.sha == cursor.head)
        {
            return quiet(log, "Waiting for checkout to match PR head");
        }
        summary = format!(
            "PR #{} · {} · {}",
            w.number,
            cursor.head,
            cursor.pending.message()
        );
        prompt = format!("{summary}. {}", task.prompt);
    }
    ctx.reserved
        .set(Some((ctx.reserve_agent)().map_err(Error::Budget)?));
    let now = (ctx.now)();
    let baseline = snapshot_pane_tokens(ctx.drive, &task.harness, &agent.pane, &task.cwd, now);
    if git_branch(cwd).as_ref() != Some(&task.branch) {
        return changed(ctx);
    }
    if !enabled(ctx, &run.hash)? {
        return quiet(log, "Destination or scheduling changed before delivery");
    }
    let pending = cursor.clone();
    if task.watch.is_some() {
        // Claim before the socket write. On an ambiguous acknowledgement
        // prefer a missed wake over an automatic duplicate.
        cursor.consume();
        save(&cursor)?;
    }
    if !enabled(ctx, &run.hash)? {
        return quiet(log, "Scheduling stopped");
    }
    if let Some(handoff) = ctx.store.handoff(ctx.run)? {
        if !state.is_idle() || state.queued {
            return Err(chat::Error::Busy.into());
        }
        prompt.push_str(&handoff);
        // Reserve and record even when the worker must stop waiting mid-turn.
        record_existing_agent(
            ctx,
            position,
            &task.harness,
            &agent.pane,
            &task.cwd,
            now,
            baseline,
        )?;
        if !enabled(ctx, &run.hash)? {
            return Err(Error::BoundTarget);
        }
        let answer = chat::task::send(endpoint, binding, &prompt, until)?;
        ctx.store.record_answer(ctx.run, &answer)?;
        return Ok(StepResult {
            ok: true,
            log_tail: "Selected chat completed its task".into(),
            pane: Some(agent.pane.clone()),
            worktree: Some(task.cwd.clone()),
            ..StepResult::default()
        });
    }
    match chat::send_bound(endpoint, binding, &prompt, task.watch.is_some(), until) {
        Err(chat::Error::Busy) if task.watch.is_some() => {
            save(&pending)?;
            return quiet(log, "Waiting for idle chat");
        }
        Err(error) => {
            suspend(
                ctx,
                "Delivery unconfirmed. Inspect the original chat before resuming.",
                false,
            )?;
            return Err(error.into());
        }
        Ok(()) => {}
    }
    record_existing_agent(
        ctx,
        position,
        &task.harness,
        &agent.pane,
        &task.cwd,
        now,
        baseline,
    )?;
    if cursor.ended {
        suspend(ctx, "Merged. Final update sent.", true)?
    } else if cursor.review_wakes >= 10 {
        suspend(
            ctx,
            "Ten consecutive review updates. Check for a loop.",
            false,
        )?
    }
    note(log, &summary);
    Ok(StepResult {
        ok: true,
        log_tail: summary,
        pane: Some(agent.pane.clone()),
        worktree: Some(task.cwd.clone()),
        ..StepResult::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch() -> Watch {
        Watch {
            slug: "lumen/app".into(),
            number: 482,
            checks: true,
            reviews: true,
            conflicts: true,
            merged: true,
        }
    }

    fn sample() -> Observation {
        Observation {
            life: Life::Open,
            head: "a".repeat(40),
            viewer: "reader".into(),
            failed: true,
            passed: false,
            conflict: Some(true),
            reviews: vec!["old".into()],
        }
    }

    #[test]
    fn bound_baseline_dedupe_busy_and_push() {
        let mut c = Cursor::default();
        let w = watch();
        let mut o = sample();
        c.observe(&w, &o);
        assert_eq!(c.pending, Changes::default());
        o.reviews.push("new".into());
        o.passed = true;
        o.failed = false;
        c.observe(&w, &o);
        c.observe(&w, &o);
        assert_eq!(c.pending.message(), "all checks passed, new review");
        c.consume();
        o.passed = false;
        o.failed = true;
        c.observe(&w, &o);
        assert_eq!(c.pending.message(), "check failed");
        o.failed = false;
        o.head = "b".repeat(40);
        o.reviews.clear();
        o.passed = false;
        o.conflict = None;
        c.observe(&w, &o);
        assert_eq!(c.pending, Changes::default());
        o.failed = true;
        o.conflict = Some(true);
        c.observe(&w, &o);
        assert_eq!(c.pending.message(), "check failed, merge conflict");
        c.consume();
        c.observe(&w, &o);
        assert_eq!(c.pending, Changes::default());
    }

    #[test]
    fn bound_terminal_events_supersede_waiting_changes() {
        let mut c = Cursor::default();
        let w = watch();
        let mut o = sample();
        c.observe(&w, &o);
        o.reviews.push("later".into());
        c.observe(&w, &o);
        for life in [Life::Closed, Life::Merged] {
            let mut next = c.clone();
            o.life = life;
            next.observe(&w, &o);
            assert!(next.ended);
            assert_eq!(
                next.pending.message(),
                if life == Life::Merged { "merged" } else { "" }
            );
        }
        let mut terminal = Cursor::default();
        terminal.observe(&w, &o);
        assert!(terminal.ended && !terminal.pending.merged);
    }

    #[test]
    fn bound_retries_and_review_loop_are_bounded() {
        let mut c = Cursor::default();
        for delta in [60, 120, 240, 480, 900, 900, 900, 900] {
            c.fail(500);
            assert_eq!(c.retry, 500 + delta);
        }
        let mut o = sample();
        c.observe(&watch(), &o);
        assert_eq!(c.failures, 0);
        for i in 0..10 {
            o.reviews.push(i.to_string());
            c.observe(&watch(), &o);
            c.consume();
        }
        assert_eq!(c.review_wakes, 10);
        o.head = "new".into();
        c.observe(&watch(), &o);
        assert_eq!(c.review_wakes, 0);
    }
}
