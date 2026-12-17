use std::{
    io::{self, Cursor, Write},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};
use sheprd_bots::{
    BotConfig, BotHome, BotSlug, MAX_QUESTION_CHARS, QUIET_MARKER,
    memory_lines::MEMORY_INDEX_LINE_CAP,
};
use uuid::Uuid;

use super::*;
use crate::cli::{self, Parsed};

#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn os_args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

fn create_test_bot(slug: &str) -> (tempfile::TempDir, BotHome) {
    let dir = tempfile::tempdir().unwrap();
    let slug = BotSlug::parse(slug).unwrap();
    let mut config = BotConfig::new(slug, "Release Manager", 1_700_000_000);
    config.observed_repos = vec!["sheprd-labs/sheprd".to_owned()];
    let home = BotHome::create_in(
        dir.path(),
        &config,
        Some("# Release Manager\n\nOwns desktop and mobile releases.\n"),
    )
    .unwrap();
    (dir, home)
}

fn run_rpc(home: BotHome, calls: &[Value]) -> Vec<Value> {
    let mut messages = vec![
        json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "0.1.0" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    ];
    messages.extend(calls.iter().cloned());

    let mut input = String::new();
    for message in &messages {
        input.push_str(&serde_json::to_string(message).unwrap());
        input.push('\n');
    }

    let output = SharedBuffer::default();
    sheprd_mcp::serve(
        server_info(),
        Cursor::new(input.into_bytes()),
        output.clone(),
        BotHandler::new(home),
    )
    .unwrap();

    let raw = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .skip(1) // skip initialize response
        .collect()
}

fn tool_call_req(id: i64, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments
        }
    })
}

fn call_tool_json(home: &BotHome, name: &str, arguments: Value) -> (bool, Value) {
    let responses = run_rpc(home.clone(), &[tool_call_req(1, name, arguments)]);
    assert_eq!(responses.len(), 1);
    let result = &responses[0]["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"].as_str().unwrap();
    let payload = if is_error {
        Value::String(text.to_owned())
    } else {
        serde_json::from_str(text).unwrap()
    };
    (is_error, payload)
}

#[test]
fn cli_parses_bot_mcp_options_and_rejects_bad_flags() {
    let parsed = cli::parse(os_args(&["bot-mcp", "--bot", "release-manager"])).unwrap();
    assert_eq!(
        parsed,
        Parsed::BotMcp(Options {
            bot: BotSlug::parse("release-manager").unwrap(),
            root: None,
        })
    );

    let with_root = cli::parse(os_args(&[
        "bot-mcp",
        "--bot",
        "scout-1",
        "--root",
        "/tmp/custom-bots",
    ]))
    .unwrap();
    assert_eq!(
        with_root,
        Parsed::BotMcp(Options {
            bot: BotSlug::parse("scout-1").unwrap(),
            root: Some(PathBuf::from("/tmp/custom-bots")),
        })
    );

    assert_eq!(
        cli::parse(os_args(&["bot-mcp", "--help"])).unwrap(),
        Parsed::Help
    );
    assert_eq!(
        cli::parse(os_args(&["bot-mcp"])),
        Err(cli::Error::MissingValue("--bot"))
    );
    assert_eq!(
        cli::parse(os_args(&["bot-mcp", "--bot"])),
        Err(cli::Error::MissingValue("--bot"))
    );
    assert_eq!(
        cli::parse(os_args(&["bot-mcp", "--bot", "scout", "--root"])),
        Err(cli::Error::MissingValue("--root"))
    );
    assert_eq!(
        cli::parse(os_args(&["bot-mcp", "--bot", "../escape"])),
        Err(cli::Error::InvalidBotSlug("../escape".to_owned()))
    );
    assert_eq!(
        cli::parse(os_args(&["bot-mcp", "--bot", "Upper"])),
        Err(cli::Error::InvalidBotSlug("Upper".to_owned()))
    );
    assert_eq!(
        cli::parse(os_args(&["bot-mcp", "--bot", "scout", "--first-run"])),
        Err(cli::Error::UnknownOption(OsString::from("--first-run")))
    );
}

#[test]
fn cli_parses_bot_preamble_options_and_renders_preamble() {
    let parsed = cli::parse(os_args(&[
        "bot-preamble",
        "--bot",
        "release-manager",
        "--root",
        "/tmp/bots",
        "--first-run",
    ]))
    .unwrap();
    assert_eq!(
        parsed,
        Parsed::BotPreamble(PreambleOptions {
            bot: BotSlug::parse("release-manager").unwrap(),
            first_run: true,
            root: Some(PathBuf::from("/tmp/bots")),
        })
    );

    let plain = cli::parse(os_args(&["bot-preamble", "--bot", "scout"])).unwrap();
    assert_eq!(
        plain,
        Parsed::BotPreamble(PreambleOptions {
            bot: BotSlug::parse("scout").unwrap(),
            first_run: false,
            root: None,
        })
    );

    assert_eq!(
        cli::parse(os_args(&["bot-preamble", "-h"])).unwrap(),
        Parsed::Help
    );
    assert_eq!(
        cli::parse(os_args(&["bot-preamble"])),
        Err(cli::Error::MissingValue("--bot"))
    );
    assert_eq!(
        cli::parse(os_args(&["bot-preamble", "--bot", "BadSlug"])),
        Err(cli::Error::InvalidBotSlug("BadSlug".to_owned()))
    );

    let (dir, home) = create_test_bot("release-manager");
    home.write_memory("- 2026-12-10 Never merge before CI finishes\n")
        .unwrap();

    let regular = render_preamble(&PreambleOptions {
        bot: BotSlug::parse("release-manager").unwrap(),
        first_run: false,
        root: Some(dir.path().to_path_buf()),
    })
    .unwrap();
    assert!(regular.contains("Release Manager"));
    assert!(regular.contains("sheprd-labs/sheprd"));
    assert!(regular.contains("Never merge before CI finishes"));
    assert!(regular.contains(QUIET_MARKER));
    assert!(!regular.contains("## First Run"));

    let first = render_preamble(&PreambleOptions {
        bot: BotSlug::parse("release-manager").unwrap(),
        first_run: true,
        root: Some(dir.path().to_path_buf()),
    })
    .unwrap();
    assert!(first.contains("## First Run"));
}

#[cfg(unix)]
#[test]
fn cli_accepts_non_utf8_root_and_rejects_non_utf8_bot() {
    use std::os::unix::ffi::OsStringExt;
    let odd = OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff]);
    let parsed = cli::parse(vec![
        OsString::from("bot-mcp"),
        OsString::from("--bot"),
        OsString::from("scout"),
        OsString::from("--root"),
        odd.clone(),
    ])
    .unwrap();
    assert_eq!(
        parsed,
        Parsed::BotMcp(Options {
            bot: BotSlug::parse("scout").unwrap(),
            root: Some(PathBuf::from(odd.clone())),
        })
    );
    assert_eq!(
        cli::parse(vec![
            OsString::from("bot-mcp"),
            OsString::from("--bot"),
            odd,
        ]),
        Err(cli::Error::NotUtf8("--bot"))
    );
}

#[test]
fn rpc_tools_list_exposes_all_coordinator_tools() {
    let (_dir, home) = create_test_bot("release-manager");
    let responses = run_rpc(
        home,
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        })],
    );
    let tools = responses[0]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let expected = [
        HOME_READ,
        ITEM_ADD,
        ITEM_LIST,
        ITEM_SHOW,
        ITEM_SET,
        ITEM_COMMENT,
        ITEM_LINK,
        WAIT_PR,
        WAIT_AT,
        WAIT_LIST,
        WAIT_CANCEL,
        SCHEDULE_LIST,
        SCHEDULE_CREATE,
        SCHEDULE_TOGGLE,
        SCHEDULE_DELETE,
        SUGGEST,
        MEMORY_FORGET,
    ];
    assert_eq!(names, expected);

    for read_only_name in [HOME_READ, ITEM_LIST, ITEM_SHOW, WAIT_LIST, SCHEDULE_LIST] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == read_only_name)
            .unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], Value::Bool(true));
    }
}

#[test]
fn rpc_home_read_caps_memory_and_lists_topics() {
    let (_dir, home) = create_test_bot("release-manager");
    let many_lines = (1..=MEMORY_INDEX_LINE_CAP + 5)
        .map(|i| format!("- 2026-12-01 Fact number {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    home.write_memory(&many_lines).unwrap();
    home.append_topic("android-releases", &["- Bump versionCode".to_owned()])
        .unwrap();
    home.append_topic("ios-releases", &["- Build OTA".to_owned()])
        .unwrap();

    let (is_error, data) = call_tool_json(&home, HOME_READ, json!({}));
    assert!(!is_error);
    assert_eq!(data["config"]["slug"], "release-manager");
    assert_eq!(data["config"]["name"], "Release Manager");
    assert!(
        data["soul"]
            .as_str()
            .unwrap()
            .contains("Owns desktop and mobile releases")
    );
    assert!(
        data["memory"]
            .as_str()
            .unwrap()
            .contains("5 more lines in MEMORY.md not loaded")
    );
    assert_eq!(data["topics"], json!(["android-releases", "ios-releases"]));
}

#[test]
fn rpc_items_lifecycle_needs_you_and_optimistic_locking() {
    let (_dir, home) = create_test_bot("release-manager");
    let thread_id = Uuid::new_v4();

    let (is_error, added) = call_tool_json(
        &home,
        ITEM_ADD,
        json!({
            "title": "Ship Android 0.0.75",
            "description": "Bump versionCode and cut release PR",
            "done_means": "PR merged and OTA link posted",
            "status": "working",
            "origin": "mobile",
            "thread_id": thread_id.to_string()
        }),
    );
    assert!(!is_error);
    assert_eq!(added["number"], 1);
    assert_eq!(added["status"], "working");
    assert_eq!(added["version"], 1);
    assert_eq!(added["origin"]["kind"], "mobile");
    assert_eq!(added["thread_id"], thread_id.to_string());

    let (is_error, linked) = call_tool_json(
        &home,
        ITEM_LINK,
        json!({
            "number": 1,
            "kind": "pr",
            "target": "sheprd-labs/sheprd#61203"
        }),
    );
    assert!(!is_error);
    assert_eq!(linked["ok"], true);

    let (is_error, comment) = call_tool_json(
        &home,
        ITEM_COMMENT,
        json!({ "number": 1, "text": "Opened PR #61203 and kicked off CI." }),
    );
    assert!(!is_error);
    assert_eq!(comment["kind"], "comment");
    assert_eq!(comment["actor"], "bot");

    let (is_error, asked) = call_tool_json(
        &home,
        ITEM_SET,
        json!({
            "number": 1,
            "status": "needs_you",
            "comment": "CI is green on PR #61203.",
            "ask": "Merge PR #61203 and build OTA?",
            "options": ["Yes, merge & build", "Wait"],
            "recommended": 0,
            "expected_version": 2
        }),
    );
    assert!(!is_error);
    assert_eq!(asked["status"], "needs_you");
    assert_eq!(asked["version"], 3);
    assert_eq!(asked["question"]["ask"], "Merge PR #61203 and build OTA?");
    assert_eq!(asked["question"]["recommended"], 0);

    // Stale expected_version must return a tool error.
    let (is_error, conflict) = call_tool_json(
        &home,
        ITEM_SET,
        json!({
            "number": 1,
            "status": "done",
            "expected_version": 2
        }),
    );
    assert!(is_error);
    assert!(conflict.as_str().unwrap().contains("version mismatch"));

    let (is_error, shown) = call_tool_json(&home, ITEM_SHOW, json!({ "number": 1 }));
    assert!(!is_error);
    assert_eq!(shown["item"]["number"], 1);
    assert_eq!(shown["links"].as_array().unwrap().len(), 1);
    assert!(shown["events"].as_array().unwrap().len() >= 3);

    // Close the item and confirm list filtering.
    let (is_error, closed) = call_tool_json(
        &home,
        ITEM_SET,
        json!({
            "number": 1,
            "status": "done",
            "close_note": "Merged and shipped.",
            "expected_version": 3
        }),
    );
    assert!(!is_error);
    assert_eq!(closed["status"], "done");
    assert_eq!(closed["close_note"], "Merged and shipped.");

    let (is_error, open_only) = call_tool_json(&home, ITEM_LIST, json!({}));
    assert!(!is_error);
    assert!(open_only["items"].as_array().unwrap().is_empty());

    let (is_error, all_items) = call_tool_json(
        &home,
        ITEM_LIST,
        json!({ "include_closed": true, "limit": 10 }),
    );
    assert!(!is_error);
    assert_eq!(all_items["items"].as_array().unwrap().len(), 1);
}

#[test]
fn rpc_waits_pr_and_at_list_and_cancel() {
    let (_dir, home) = create_test_bot("release-manager");
    let (is_error, item) = call_tool_json(&home, ITEM_ADD, json!({ "title": "Watch release PR" }));
    assert!(!is_error);
    let item_number = item["number"].as_i64().unwrap();

    let (is_error, pr_wait) = call_tool_json(
        &home,
        WAIT_PR,
        json!({
            "name": "PR #61203 CI",
            "repo": "sheprd-labs/sheprd",
            "number": 61203,
            "prompt": "Check CI result and report back",
            "item_number": item_number,
            "deadline_at": "2026-12-16T00:00:00Z"
        }),
    );
    assert!(!is_error);
    assert_eq!(pr_wait["kind"]["kind"], "pr");
    assert_eq!(pr_wait["kind"]["repo"], "sheprd-labs/sheprd");
    assert_eq!(pr_wait["kind"]["number"], 61203);
    assert_eq!(pr_wait["state"], "active");

    let (is_error, at_wait) = call_tool_json(
        &home,
        WAIT_AT,
        json!({
            "name": "Quota reset check",
            "fire_at": "2026-12-16T02:00:00Z",
            "prompt": "Retry queued worker run"
        }),
    );
    assert!(!is_error);
    assert_eq!(at_wait["kind"]["kind"], "at");
    assert_eq!(at_wait["state"], "active");

    // Epoch-second `fire_at` and default 2h PR wait deadline both work.
    let (is_error, epoch_wait) = call_tool_json(
        &home,
        WAIT_AT,
        json!({
            "name": "Epoch reminder",
            "fire_at": 1_800_000_000,
            "prompt": "Follow up"
        }),
    );
    assert!(!is_error);
    assert_eq!(epoch_wait["kind"]["fire_at"], 1_800_000_000);

    let (is_error, default_deadline_pr) = call_tool_json(
        &home,
        WAIT_PR,
        json!({
            "name": "PR default deadline",
            "repo": "sheprd-labs/sheprd",
            "number": 61204,
            "prompt": "Check PR status"
        }),
    );
    assert!(!is_error);
    assert!(default_deadline_pr["deadline_at"].as_i64().unwrap() > 0);

    let (is_error, active_list) = call_tool_json(&home, WAIT_LIST, json!({}));
    assert!(!is_error);
    assert_eq!(active_list["waits"].as_array().unwrap().len(), 4);

    let wait_id = pr_wait["id"].as_str().unwrap();
    let (is_error, canceled) = call_tool_json(&home, WAIT_CANCEL, json!({ "id": wait_id }));
    assert!(!is_error);
    assert_eq!(canceled["canceled"], true);

    let (is_error, after_cancel) = call_tool_json(&home, WAIT_LIST, json!({ "active_only": true }));
    assert!(!is_error);
    assert_eq!(after_cancel["waits"].as_array().unwrap().len(), 3);

    let (is_error, all_waits) = call_tool_json(&home, WAIT_LIST, json!({ "active_only": false }));
    assert!(!is_error);
    assert_eq!(all_waits["waits"].as_array().unwrap().len(), 4);

    // Item should have the PR wait auto-linked.
    let (is_error, shown) = call_tool_json(&home, ITEM_SHOW, json!({ "number": item_number }));
    assert!(!is_error);
    assert!(
        shown["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|link| link["kind"] == "wait" && link["target"] == wait_id)
    );
}

#[test]
fn rpc_schedules_suggestions_and_memory_forget() {
    let (_dir, home) = create_test_bot("release-manager");
    home.write_memory(
        "- 2026-12-01 Ship Android via legacy script\n\
         - Always ask before merging release PRs\n",
    )
    .unwrap();

    // Schedules: create, list, toggle, delete.
    let (is_error, created) = call_tool_json(
        &home,
        SCHEDULE_CREATE,
        json!({
            "name": "weekday-release-check",
            "schedule": { "kind": "at", "time": "09:00", "days": "weekdays" },
            "prompt": "Check if unreleased mobile commits exist",
            "precheck": "git status --porcelain",
            "enabled": true
        }),
    );
    assert!(!is_error);
    let schedule_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["enabled"], true);

    let (is_error, list) = call_tool_json(&home, SCHEDULE_LIST, json!({}));
    assert!(!is_error);
    assert_eq!(list["schedules"].as_array().unwrap().len(), 1);

    let (is_error, toggled) = call_tool_json(
        &home,
        SCHEDULE_TOGGLE,
        json!({ "id": schedule_id, "enabled": false }),
    );
    assert!(!is_error);
    assert_eq!(toggled["enabled"], false);

    let (is_error, deleted) = call_tool_json(&home, SCHEDULE_DELETE, json!({ "id": schedule_id }));
    assert!(!is_error);
    assert_eq!(deleted["deleted"], true);

    let (is_error, empty_list) = call_tool_json(&home, SCHEDULE_LIST, json!({}));
    assert!(!is_error);
    assert!(empty_list["schedules"].as_array().unwrap().is_empty());

    // Suggestions: create and deduplicate open title.
    let (is_error, sug1) = call_tool_json(
        &home,
        SUGGEST,
        json!({
            "title": "Cut Android 0.0.75",
            "why": "4 mobile commits landed since 0.0.74",
            "ask": "Prepare the Android 0.0.75 release bump PR",
            "link": "https://github.com/sheprd-labs/sheprd/pulls"
        }),
    );
    assert!(!is_error);
    assert_eq!(sug1["state"], "open");

    let (is_error, sug2) = call_tool_json(
        &home,
        SUGGEST,
        json!({
            "title": "cut android 0.0.75",
            "why": "5 mobile commits landed since 0.0.74",
            "ask": "Prepare the Android 0.0.75 release bump PR"
        }),
    );
    assert!(!is_error);
    assert_eq!(sug2["id"], sug1["id"]);

    // Memory forget: removes matching line, archives it, keeps non-matching line.
    let (is_error, forgotten) =
        call_tool_json(&home, MEMORY_FORGET, json!({ "query": "legacy script" }));
    assert!(!is_error);
    assert_eq!(forgotten["count"], 1);
    assert!(!home.read_memory().unwrap().contains("legacy script"));
    assert!(home.read_memory().unwrap().contains("Always ask"));
    assert!(home.read_archive().unwrap().contains("legacy script"));
    assert_eq!(home.list_snapshots().unwrap().len(), 1);
}

#[test]
fn rpc_rejects_invalid_inputs_and_unknown_tools() {
    let (_dir, home) = create_test_bot("release-manager");

    // Unknown tool returns a JSON-RPC error response.
    let responses = run_rpc(
        home.clone(),
        &[tool_call_req(1, "bot_nonexistent", json!({}))],
    );
    assert!(responses[0].get("error").is_some());

    // Seed item #1 for item_set / item_link validation checks.
    let (is_error, _) = call_tool_json(&home, ITEM_ADD, json!({ "title": "Check validation" }));
    assert!(!is_error);

    let invalid_calls = [
        (ITEM_ADD, json!({ "title": "   " })),
        (ITEM_ADD, json!({ "title": "x", "status": "bogus" })),
        (ITEM_ADD, json!({ "title": "x", "thread_id": "not-a-uuid" })),
        (
            ITEM_ADD,
            json!({ "title": "x", "origin": "carrier-pigeon" }),
        ),
        (ITEM_SHOW, json!({ "number": 0 })),
        (ITEM_SHOW, json!({ "number": 999 })),
        (ITEM_SET, json!({ "number": 1 })),
        (ITEM_SET, json!({ "number": 1, "status": "needs_you" })),
        (ITEM_SET, json!({ "number": 1, "options": ["A"] })),
        (
            ITEM_SET,
            json!({ "number": 1, "ask": "Pick?", "options": ["A"], "recommended": 2 }),
        ),
        (
            ITEM_SET,
            json!({ "number": 1, "ask": "x".repeat(MAX_QUESTION_CHARS + 1) }),
        ),
        (ITEM_COMMENT, json!({ "number": 1, "text": "   " })),
        (
            ITEM_LINK,
            json!({ "number": 1, "kind": "unknown", "target": "foo" }),
        ),
        (
            WAIT_PR,
            json!({ "name": "ci", "repo": "bad-repo", "number": 1, "prompt": "go" }),
        ),
        (
            WAIT_PR,
            json!({ "name": "ci", "repo": "a/b", "number": 0, "prompt": "go" }),
        ),
        (
            WAIT_PR,
            json!({ "name": "ci", "repo": "a/b", "number": 1, "prompt": "go", "item_number": 99 }),
        ),
        (
            WAIT_AT,
            json!({ "name": "later", "fire_at": "not-a-timestamp", "prompt": "go" }),
        ),
        (WAIT_CANCEL, json!({ "id": "not-a-uuid" })),
        (
            SCHEDULE_CREATE,
            json!({
                "name": "bad-time",
                "schedule": { "kind": "at", "time": "25:99" },
                "prompt": "go"
            }),
        ),
        (
            SCHEDULE_CREATE,
            json!({
                "name": "bad-cron",
                "schedule": { "kind": "cron", "expr": "* * *" },
                "prompt": "go"
            }),
        ),
        (
            SCHEDULE_TOGGLE,
            json!({ "id": "not-a-uuid", "enabled": true }),
        ),
        (SCHEDULE_DELETE, json!({ "id": Uuid::new_v4().to_string() })),
        (SUGGEST, json!({ "title": "t", "why": "w", "ask": "  " })),
        (MEMORY_FORGET, json!({ "query": "   " })),
    ];

    for (tool, args) in invalid_calls {
        let (is_error, payload) = call_tool_json(&home, tool, args.clone());
        assert!(
            is_error,
            "expected `{tool}` with {args} to fail, got {payload}"
        );
    }
}
