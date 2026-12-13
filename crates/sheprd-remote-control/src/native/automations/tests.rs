#![allow(clippy::unwrap_used)]

use super::*;

fn request(repo: &str, kind: &str, value: &str) -> Body {
    serde_json::from_value(json!({"id":uuid::Uuid::new_v4(),"request":{"action":"check","draft":{
        "repo":repo,"name":"daily","task":"Notify \"the team\"","agent":"notify","kind":kind,"value":value,
        "days":"weekdays","zone":"Europe/Paris","reuse":false
    }}})).unwrap()
}

fn draft(body: &Body) -> &draft::Draft {
    let Request::Check { draft } = &body.request else {
        unreachable!()
    };
    draft
}

fn check(status: &Status, draft: &draft::Draft, reviewed: Option<&str>) -> Result<Value> {
    draft::check_with(status, draft, reviewed, |source| {
        report::DraftPlan::build(source).map_err(|e| invalid(&e.to_string()))
    })
}

#[test]
fn an_unrelated_plan_cannot_authorize_a_draft() {
    let (_dir, status) = fixture();
    let input = request(&status.repos[0], "manual", "");
    let result = draft::check_with(&status, draft(&input), None, |_| {
        Ok(report::DraftPlan {
            hash: "unrelated".into(),
            text: "stale plan".into(),
            uses_run: false,
        })
    });
    assert_eq!(result.unwrap_err().0, StatusCode::CONFLICT);
}

fn fixture() -> (tempfile::TempDir, Status) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir
        .path()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    (
        dir,
        Status {
            repos: vec![repo],
            ..Status::default()
        },
    )
}

#[test]
fn templates_pass_the_real_planner_without_installing_or_starting_anything() {
    let (dir, status) = fixture();
    for (kind, value) in [
        ("manual", ""),
        ("at", "09:00"),
        ("cron", "0 9 * * 1-5"),
        ("every", "6h"),
        ("commit", "90s"),
        ("push", "90s"),
        ("pr", "ci_failed"),
    ] {
        let input = request(&status.repos[0], kind, value);
        let answer = check(&status, draft(&input), None).unwrap();
        assert!(answer["plan"].as_str().unwrap().contains("notify"));
        let mut agent = serde_json::to_value(&input).unwrap();
        agent["request"]["draft"]["agent"] = json!("claude");
        agent["request"]["draft"]["reuse"] = json!(true);
        let agent = serde_json::from_value(agent).unwrap();
        assert_eq!(check(&status, draft(&agent), None).is_ok(), kind != "pr");
    }
    assert!(!dir.path().join(".herdr").exists());
    assert!(
        check(
            &status,
            draft(&request(&status.repos[0], "cron", "not cron")),
            None
        )
        .is_err()
    );
}

#[test]
fn saving_checks_the_reviewed_bytes_and_never_clobbers_another_file() {
    let (dir, status) = fixture();
    let input = request(&status.repos[0], "manual", "");
    let review = check(&status, draft(&input), None).unwrap();
    let token = review["reviewed"].as_str();
    let changed = request(&status.repos[0], "every", "6h");
    assert!(check(&status, draft(&changed), token).is_err());
    let outside = request("/not-registered", "manual", "");
    assert!(check(&status, draft(&outside), None).is_err());
    check(&status, draft(&input), token).unwrap();
    let path = dir.path().join(".herdr/automations/daily.luau");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), review["source"]);
    std::fs::write(&path, "another editor").unwrap();
    assert!(check(&status, draft(&input), token).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "another editor");
}

#[test]
fn submissions_are_bound_to_device_and_payload_and_uncertainty_is_sticky() {
    let dir = tempfile::tempdir().unwrap();
    let mut body = request("/repo", "manual", "");
    let reply = json!({"message":"submitted"});
    receipt::once(dir.path(), "a", &body, || Ok(reply.clone())).unwrap();
    assert_eq!(
        receipt::once(dir.path(), "a", &body, || unreachable!()).unwrap(),
        reply
    );
    assert!(receipt::once(dir.path(), "b", &body, || Err(unavailable())).is_err());
    assert!(receipt::once(dir.path(), "b", &body, || unreachable!()).is_err());
    body.request = request("/repo", "every", "2h").request;
    assert!(receipt::once(dir.path(), "a", &body, || unreachable!()).is_err());
}

#[test]
fn rejects_unapproved_stale_empty_and_mismatched_targets_before_dispatch() {
    let (dir, mut status) = fixture();
    let file = dir.path().join("check.luau");
    std::fs::write(&file, "check").unwrap();
    let source = Source::read(&file).unwrap();
    let script: ScriptStatus = serde_json::from_value(json!({
        "name":"check","path":file,"state":"active","hash":source.hash,
        "plan":"check","triggers":[{"index":0,"schedule":"manual","zone":"","for_each":"space"}]
    }))
    .unwrap();
    status.daemon.running = true;
    status.scripts.push(script);
    let layout = Layout::default();
    let mut intent = Request::Run {
        script: digest(&status.scripts[0].path),
        hash: source.hash,
        trigger: 0,
        target: None,
    };
    assert!(dispatch(&status, &layout, &intent).is_err());
    if let Request::Run { target, .. } = &mut intent {
        *target = Some("unknown".into());
    }
    assert!(dispatch(&status, &layout, &intent).is_err());
    status.scripts[0].state = ScriptState::AwaitingApproval;
    assert!(dispatch(&status, &layout, &intent).is_err());
    status.scripts[0].hash = "changed".into();
    assert!(dispatch(&status, &layout, &intent).is_err());
    assert!(serde_json::from_value::<Request>(json!({"action":"approve"})).is_err());
}

#[test]
fn escapes_control_characters_and_bounds_unicode() {
    let output = clean("abc\u{202e}\u{1b}\n🚦", 18);
    assert!(!output.contains(['\u{202e}', '\u{1b}']));
    assert!(output.len() <= 18);
}

#[test]
fn only_unchanged_templates_reopen_in_the_form_and_stale_edits_fail() {
    let (dir, mut status) = fixture();
    let input = request(&status.repos[0], "at", "09:00");
    let review = check(&status, draft(&input), None).unwrap();
    check(&status, draft(&input), review["reviewed"].as_str()).unwrap();
    let path = dir
        .path()
        .canonicalize()
        .unwrap()
        .join(".herdr/automations/daily.luau");
    let script = serde_json::from_value(json!({
        "name":"daily", "path":path, "repo":status.repos[0], "state":"active",
        "hash":review["hash"], "plan":review["plan"], "triggers":[]
    }))
    .unwrap();
    let source = draft::editable(&script).unwrap();
    assert!(draft::template(&script, &format!("{source}-- desktop edit")).is_none());
    let mut fields = serde_json::to_value(draft::template(&script, &source).unwrap()).unwrap();
    assert_eq!(fields["zone"], "Europe/Paris");
    fields["zone"] = json!("America/Chicago");
    let edit = serde_json::from_value(fields).unwrap();
    status.scripts.push(script);
    let second = check(&status, &edit, None).unwrap();
    assert!(
        second["source"]
            .as_str()
            .unwrap()
            .contains("America/Chicago")
    );
    std::fs::write(&path, "-- another editor").unwrap();
    assert!(check(&status, &edit, second["reviewed"].as_str()).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "-- another editor");
}

#[test]
fn bound_plans_are_single_destination_and_require_fresh_approval() {
    let (dir, status) = fixture();
    let mut body = serde_json::to_value(request(&status.repos[0], "every", "1m")).unwrap();
    let d = &mut body["request"]["draft"];
    d["agent"] = json!("codex");
    d["binding"] = json!({"workspace":"demo","cwd":"/projects/lumen","branch":"fix"});
    let new: Body = serde_json::from_value(body.clone()).unwrap();
    let plan = check(&status, draft(&new), None).unwrap();
    assert!(plan["plan"].as_str().unwrap().contains("new chat each run"));
    assert!(!plan["source"].as_str().unwrap().contains("for_each"));
    let d = &mut body["request"]["draft"];
    d["name"] = json!("watch-aaaaaaaaaaaaaaaa-482");
    d["binding"]["chat"] = json!("a".repeat(64));
    d["binding"]["watch"] = json!({"slug":"lumen/app","number":482,"checks":true,"reviews":true,"conflicts":false,"merged":true});
    let watch: Body = serde_json::from_value(body.clone()).unwrap();
    let result = check(&status, draft(&watch), None).unwrap();
    assert!(result["plan"].as_str().unwrap().contains("lumen/app#482"));
    assert!(result["plan"].as_str().unwrap().contains("new reviews"));
    let path = dir.path().join("watch-aaaaaaaaaaaaaaaa-482.luau");
    std::fs::write(&path, result["source"].as_str().unwrap()).unwrap();
    let mut script:ScriptStatus=serde_json::from_value(json!({
        "name":"watch-aaaaaaaaaaaaaaaa-482","repo":status.repos[0],"path":path,"state":"awaiting-approval",
        "hash":result["hash"],"triggers":[]
    })).unwrap();
    let binding = draft::watch_binding(&script).unwrap();
    assert_eq!(binding.watch.unwrap().number, 482);
    script.hash = "stale".into();
    assert!(draft::watch_binding(&script).is_none());
    body["request"]["draft"]["binding"]["branch"] = json!("another");
    let different: Body = serde_json::from_value(body.clone()).unwrap();
    assert!(check(&status, draft(&different), result["reviewed"].as_str()).is_err());
    body["request"]["draft"]["binding"]["chat"] = Value::Null;
    let unbound: Body = serde_json::from_value(body).unwrap();
    assert!(check(&status, draft(&unbound), None).is_err());
    assert!(!dir.path().join(".herdr").exists());
}

fn open_checkout() -> (tempfile::TempDir, Status, Layout) {
    let (dir, status) = fixture();
    let repo = &status.repos[0];
    let git = sheprd_client::new_command("git")
        .args(["init", "--quiet", "-b", "topic", repo])
        .status()
        .unwrap();
    assert!(git.success());
    let layout = Layout {
        connected: true,
        boot: "boot1".into(),
        working: 0,
        workspaces: vec![hub::Workspace {
            id: "w1".into(),
            label: "Lumen".into(),
            cwd: repo.clone(),
            branch: Some("topic".into()),
            worktree: None,
            session: None,
            chats: vec![],
            terminals: vec![],
        }],
    };
    (dir, status, layout)
}

#[test]
fn destinations_exclude_named_sessions_even_when_the_checkout_is_unique() {
    let (_dir, status, mut layout) = open_checkout();
    assert_eq!(targets(&layout, &status.repos).len(), 1);
    for id in ["herdr:work:w1", "herdr:work@Ubuntu:w1"] {
        layout.workspaces[0].id = id.into();
        assert!(targets(&layout, &status.repos).is_empty());
    }
    layout.workspaces[0].id = "core:w1".into();
    assert_eq!(targets(&layout, &status.repos)[0].workspace, "core:w1");
}

#[test]
fn queued_target_requires_the_same_host_workspace_branch_and_boot() {
    let (_dir, status, mut layout) = open_checkout();
    let repo = &status.repos[0];
    let target = targets(&layout, &status.repos).pop().unwrap();
    let space = report::ConfirmedSpace {
        target: target.id,
        workspace: target.workspace,
        repo: target.repo,
        cwd: target.cwd,
        branch: target.branch,
        script_hash: "revision".into(),
    };
    assert!(still_current(&layout, &space));
    layout.boot = "boot2".into();
    assert!(!still_current(&layout, &space));
    layout.boot = "boot1".into();
    layout.workspaces[0].id = "w2".into();
    assert!(!still_current(&layout, &space));
    layout.workspaces[0].id = "w1".into();
    std::fs::write(Path::new(repo).join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    assert!(!still_current(&layout, &space));
}
