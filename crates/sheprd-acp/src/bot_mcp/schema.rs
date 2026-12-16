//! MCP tool definitions and JSON Schemas for `bot-mcp`.

use serde_json::json;
use sheprd_bots::{MAX_QUESTION_CHARS, MAX_QUESTION_OPTIONS, memory_lines::MEMORY_INDEX_LINE_CAP};
use sheprd_mcp::{Annotations, Tool};

use super::{
    DEFAULT_ITEM_LIST_LIMIT, HOME_READ, ITEM_ADD, ITEM_COMMENT, ITEM_LINK, ITEM_LIST, ITEM_SET,
    ITEM_SHOW, MEMORY_FORGET, SCHEDULE_CREATE, SCHEDULE_DELETE, SCHEDULE_LIST, SCHEDULE_TOGGLE,
    SUGGEST, WAIT_AT, WAIT_CANCEL, WAIT_LIST, WAIT_PR,
};

pub(super) fn tool_definitions() -> Vec<Tool> {
    let read_only = Some(Annotations {
        read_only_hint: true,
        destructive_hint: false,
        idempotent_hint: true,
        open_world_hint: false,
    });
    let write = Some(Annotations {
        read_only_hint: false,
        destructive_hint: false,
        idempotent_hint: false,
        open_world_hint: false,
    });
    let write_idempotent = Some(Annotations {
        read_only_hint: false,
        destructive_hint: false,
        idempotent_hint: true,
        open_world_hint: false,
    });
    let destructive = Some(Annotations {
        read_only_hint: false,
        destructive_hint: true,
        idempotent_hint: false,
        open_world_hint: false,
    });
    let status_enum = json!([
        "planned",
        "working",
        "waiting",
        "needs_you",
        "done",
        "canceled"
    ]);
    let link_kind_enum = json!([
        "worker",
        "pr",
        "url",
        "file",
        "wait",
        "automation",
        "thread"
    ]);

    vec![
        Tool {
            name: HOME_READ.to_owned(),
            title: Some("Read bot home".to_owned()),
            description: format!(
                "Read this bot's `bot.toml` config, `SOUL.md`, `MEMORY.md` (capped at {MEMORY_INDEX_LINE_CAP} lines), and topic names."
            ),
            input_schema: json!({ "type": "object", "properties": {} }),
            annotations: read_only,
        },
        Tool {
            name: ITEM_ADD.to_owned(),
            title: Some("Add work item".to_owned()),
            description: "Create a new tracked work item in this bot's SQLite store.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "minLength": 1 },
                    "description": { "type": "string" },
                    "done_means": { "type": "string" },
                    "status": { "type": "string", "enum": status_enum },
                    "origin": { "description": "`desktop`, `mobile`, or tagged origin object" },
                    "thread_id": { "type": "string", "format": "uuid" }
                },
                "required": ["title"]
            }),
            annotations: write,
        },
        Tool {
            name: ITEM_LIST.to_owned(),
            title: Some("List work items".to_owned()),
            description: "List tracked work items (open items by default, up to 200).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "include_closed": { "type": "boolean", "default": false },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": DEFAULT_ITEM_LIST_LIMIT }
                }
            }),
            annotations: read_only,
        },
        Tool {
            name: ITEM_SHOW.to_owned(),
            title: Some("Show work item".to_owned()),
            description: "Return one work item, its attached links, and its chronological events.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "number": { "type": "integer", "minimum": 1 } },
                "required": ["number"]
            }),
            annotations: read_only,
        },
        Tool {
            name: ITEM_SET.to_owned(),
            title: Some("Update work item".to_owned()),
            description: format!(
                "Update an item's status, comment, `needs_you` question (`ask` <= {MAX_QUESTION_CHARS} chars, up to {MAX_QUESTION_OPTIONS} `options`, optional `recommended` index), `wait_note`, or `close_note`, with optional optimistic locking via `expected_version`."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "number": { "type": "integer", "minimum": 1 },
                    "status": { "type": "string", "enum": status_enum },
                    "comment": { "type": "string" },
                    "ask": { "type": "string", "minLength": 1, "maxLength": MAX_QUESTION_CHARS },
                    "options": {
                        "type": "array",
                        "items": { "type": "string", "minLength": 1 },
                        "maxItems": MAX_QUESTION_OPTIONS
                    },
                    "recommended": { "type": "integer", "minimum": 0 },
                    "wait_note": { "type": "string" },
                    "close_note": { "type": "string" },
                    "expected_version": { "type": "integer", "minimum": 1 }
                },
                "required": ["number"]
            }),
            annotations: write,
        },
        Tool {
            name: ITEM_COMMENT.to_owned(),
            title: Some("Comment on work item".to_owned()),
            description: "Append a progress comment event to a work item without changing its status.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "number": { "type": "integer", "minimum": 1 },
                    "text": { "type": "string", "minLength": 1 }
                },
                "required": ["number", "text"]
            }),
            annotations: write,
        },
        Tool {
            name: ITEM_LINK.to_owned(),
            title: Some("Link resource to work item".to_owned()),
            description: "Attach a deduplicated link (`worker`, `pr`, `url`, `file`, `wait`, `automation`, or `thread`) to a work item.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "number": { "type": "integer", "minimum": 1 },
                    "kind": { "type": "string", "enum": link_kind_enum },
                    "target": { "type": "string", "minLength": 1 }
                },
                "required": ["number", "kind", "target"]
            }),
            annotations: write_idempotent,
        },
        Tool {
            name: WAIT_PR.to_owned(),
            title: Some("Wait on GitHub PR".to_owned()),
            description: "Register a one-shot wait on a GitHub PR (`owner/repo#number`) that fires once on CI completion, conflict, review, merge/close, or deadline (default 2h).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1 },
                    "repo": { "type": "string", "description": "GitHub repository as `owner/repo`" },
                    "number": { "type": "integer", "minimum": 1 },
                    "prompt": { "type": "string", "minLength": 1 },
                    "item_number": { "type": "integer", "minimum": 1 },
                    "deadline_at": { "description": "Unix epoch seconds or RFC 3339 timestamp" }
                },
                "required": ["name", "repo", "number", "prompt"]
            }),
            annotations: write,
        },
        Tool {
            name: WAIT_AT.to_owned(),
            title: Some("Wait until time".to_owned()),
            description: "Register a one-shot time reminder firing once at `fire_at` (Unix epoch seconds or RFC 3339 timestamp).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1 },
                    "fire_at": { "description": "Unix epoch seconds or RFC 3339 timestamp" },
                    "prompt": { "type": "string", "minLength": 1 },
                    "item_number": { "type": "integer", "minimum": 1 }
                },
                "required": ["name", "fire_at", "prompt"]
            }),
            annotations: write,
        },
        Tool {
            name: WAIT_LIST.to_owned(),
            title: Some("List one-shot waits".to_owned()),
            description: "List registered one-shot waits (active waits only by default).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "active_only": { "type": "boolean", "default": true } }
            }),
            annotations: read_only,
        },
        Tool {
            name: WAIT_CANCEL.to_owned(),
            title: Some("Cancel one-shot wait".to_owned()),
            description: "Cancel an active one-shot wait by UUID.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "id": { "type": "string", "format": "uuid" } },
                "required": ["id"]
            }),
            annotations: write,
        },
        Tool {
            name: SCHEDULE_LIST.to_owned(),
            title: Some("List recurring schedules".to_owned()),
            description: "List all recurring triggers configured for this bot.".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
            annotations: read_only,
        },
        Tool {
            name: SCHEDULE_CREATE.to_owned(),
            title: Some("Create recurring schedule".to_owned()),
            description: "Create a recurring bot trigger (`at`, `every`, or 5-field `cron`) with an optional shell `precheck`.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1 },
                    "schedule": {
                        "type": "object",
                        "description": "Tagged schedule: `{\"kind\":\"at\",\"time\":\"09:00\",\"days\"?:...,\"tz\"?:...}`, `{\"kind\":\"every\",\"interval\":\"4h\"}`, or `{\"kind\":\"cron\",\"expr\":\"0 9 * * 1-5\",\"tz\"?:...}`"
                    },
                    "prompt": { "type": "string", "minLength": 1 },
                    "precheck": { "type": "string" },
                    "enabled": { "type": "boolean", "default": true }
                },
                "required": ["name", "schedule", "prompt"]
            }),
            annotations: write,
        },
        Tool {
            name: SCHEDULE_TOGGLE.to_owned(),
            title: Some("Toggle recurring schedule".to_owned()),
            description: "Enable or disable a recurring trigger by UUID.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "format": "uuid" },
                    "enabled": { "type": "boolean" }
                },
                "required": ["id", "enabled"]
            }),
            annotations: write_idempotent,
        },
        Tool {
            name: SCHEDULE_DELETE.to_owned(),
            title: Some("Delete recurring schedule".to_owned()),
            description: "Delete a recurring trigger permanently by UUID.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "id": { "type": "string", "format": "uuid" } },
                "required": ["id"]
            }),
            annotations: destructive,
        },
        Tool {
            name: SUGGEST.to_owned(),
            title: Some("Record proactive suggestion".to_owned()),
            description: "Propose a concrete next step for the owner (deduplicates open suggestions with the same title).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "minLength": 1 },
                    "why": { "type": "string", "minLength": 1 },
                    "ask": { "type": "string", "minLength": 1 },
                    "link": { "type": "string" }
                },
                "required": ["title", "why", "ask"]
            }),
            annotations: write,
        },
        Tool {
            name: MEMORY_FORGET.to_owned(),
            title: Some("Forget memory lines".to_owned()),
            description: "Remove matching bullet lines from `MEMORY.md` and archive them into `memory/archive.md` (with an Undo snapshot).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "query": { "type": "string", "minLength": 1 } },
                "required": ["query"]
            }),
            annotations: write,
        },
    ]
}
