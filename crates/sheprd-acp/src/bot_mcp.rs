//! `sheprd-acp bot-mcp --bot SLUG [--root DIR]` and
//! `sheprd-acp bot-preamble --bot SLUG [--root DIR] [--first-run]`.
//!
//! Serves typed, bounded coordinator-bot tools over stdio MCP (`sheprd-mcp`)
//! backed by `sheprd-bots` (`BotHome` + WAL SQLite `Store`), and renders the
//! system preamble for a coordinator bot thread.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    str::FromStr,
};

use serde::Serialize;
use serde_json::{Map, Value, json};
use sheprd_bots::{
    BotHome, BotSlug, ItemActor, ItemLinkKind, ItemQuestion, ItemStatus, ItemUpdate,
    MAX_QUESTION_OPTIONS, NewItem, NewSuggestion, NewTrigger, NewWait, WaitKind,
    memory_lines::{MEMORY_INDEX_LINE_CAP, cap_memory_index},
};
use sheprd_mcp::{Call, Handler, ServerInfo, Tool, ToolResult, UnknownTool};

mod args;
mod schema;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

use args::{
    MAX_LINK_TARGET_BYTES, MAX_LONG_TEXT_BYTES, MAX_SHORT_TEXT_BYTES, optional_bool,
    optional_origin, optional_positive_i64, optional_positive_usize, optional_status,
    optional_string_list, optional_text, optional_timestamp, optional_usize, optional_uuid,
    required_bool, required_positive_i64, required_positive_u64, required_repo, required_schedule,
    required_text, required_timestamp, required_uuid,
};

/// The name agents know the coordinator-bot MCP server by.
pub(crate) const NAME: &str = "sheprd-bot";
/// The subcommand that serves coordinator-bot MCP tools on stdio.
pub(crate) const COMMAND: &str = "bot-mcp";
/// The subcommand that prints a coordinator bot's system preamble.
pub(crate) const PREAMBLE_COMMAND: &str = "bot-preamble";
/// Environment variable overriding the default bots root directory.
pub(crate) const BOTS_ROOT_ENV: &str = "SHEPRD_BOTS_ROOT";

const HOME_READ: &str = "bot_home_read";
const ITEM_ADD: &str = "bot_item_add";
const ITEM_LIST: &str = "bot_item_list";
const ITEM_SHOW: &str = "bot_item_show";
const ITEM_SET: &str = "bot_item_set";
const ITEM_COMMENT: &str = "bot_item_comment";
const ITEM_LINK: &str = "bot_item_link";
const WAIT_PR: &str = "bot_wait_pr";
const WAIT_AT: &str = "bot_wait_at";
const WAIT_LIST: &str = "bot_wait_list";
const WAIT_CANCEL: &str = "bot_wait_cancel";
const SCHEDULE_LIST: &str = "bot_schedule_list";
const SCHEDULE_CREATE: &str = "bot_schedule_create";
const SCHEDULE_TOGGLE: &str = "bot_schedule_toggle";
const SCHEDULE_DELETE: &str = "bot_schedule_delete";
const SUGGEST: &str = "bot_suggest";
const MEMORY_FORGET: &str = "bot_memory_forget";

const DEFAULT_ITEM_LIST_LIMIT: usize = 50;
const MAX_ITEM_EVENTS: usize = 200;
const DEFAULT_PR_WAIT_DEADLINE_SECS: i64 = 2 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub bot: BotSlug,
    pub root: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreambleOptions {
    pub bot: BotSlug,
    pub first_run: bool,
    pub root: Option<PathBuf>,
}

/// Resolves the bots root directory: explicit `--root`, else `SHEPRD_BOTS_ROOT`
/// when set and non-empty, else [`sheprd_bots::default_bots_root`].
pub(crate) fn resolve_root(explicit: Option<&Path>) -> sheprd_bots::Result<PathBuf> {
    if let Some(root) = explicit {
        return Ok(root.to_path_buf());
    }
    if let Some(env_root) = std::env::var_os(BOTS_ROOT_ENV)
        && !env_root.is_empty()
    {
        return Ok(PathBuf::from(env_root));
    }
    sheprd_bots::default_bots_root()
}

fn open_home(bot: &BotSlug, root: Option<&Path>) -> anyhow::Result<BotHome> {
    let bots_root = resolve_root(root)?;
    Ok(BotHome::open_in(&bots_root, bot.clone())?)
}

/// Serves coordinator-bot tools for `options.bot` on stdin/stdout.
pub(crate) fn run(options: Options) -> anyhow::Result<()> {
    let home = open_home(&options.bot, options.root.as_deref())?;
    let handler = BotHandler::new(home);
    let info = server_info();
    sheprd_mcp::serve(info, io::BufReader::new(io::stdin()), io::stdout(), handler)?;
    Ok(())
}

/// Builds and prints a coordinator bot's system preamble to stdout.
pub(crate) fn run_preamble(options: PreambleOptions) -> anyhow::Result<()> {
    let preamble = render_preamble(&options)?;
    println!("{preamble}");
    Ok(())
}

pub(crate) fn render_preamble(options: &PreambleOptions) -> anyhow::Result<String> {
    let home = open_home(&options.bot, options.root.as_deref())?;
    let config = home.read_config()?;
    let soul = home.read_soul()?;
    let memory = home.read_memory()?;
    Ok(sheprd_bots::preamble::build_preamble(
        &config,
        &soul,
        &memory,
        options.first_run,
    ))
}

pub(crate) fn server_info() -> ServerInfo {
    ServerInfo {
        name: NAME.to_owned(),
        title: Some("Sheprd coordinator bot".to_owned()),
        version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

/// `bot-mcp`'s arguments: `--bot SLUG [--root DIR]`.
pub(crate) fn parse(
    mut args: impl Iterator<Item = OsString>,
) -> Result<crate::cli::Parsed, crate::cli::Error> {
    let mut bot = None;
    let mut root = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(crate::cli::Parsed::Help),
            Some("--bot") => bot = Some(parse_bot_slug(args.next())?),
            Some("--root") => {
                root = Some(PathBuf::from(
                    args.next()
                        .ok_or(crate::cli::Error::MissingValue("--root"))?,
                ));
            }
            _ => return Err(crate::cli::Error::UnknownOption(arg)),
        }
    }
    let bot = bot.ok_or(crate::cli::Error::MissingValue("--bot"))?;
    Ok(crate::cli::Parsed::BotMcp(Options { bot, root }))
}

/// `bot-preamble`'s arguments: `--bot SLUG [--root DIR] [--first-run]`.
pub(crate) fn parse_preamble(
    mut args: impl Iterator<Item = OsString>,
) -> Result<crate::cli::Parsed, crate::cli::Error> {
    let mut bot = None;
    let mut root = None;
    let mut first_run = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(crate::cli::Parsed::Help),
            Some("--bot") => bot = Some(parse_bot_slug(args.next())?),
            Some("--root") => {
                root = Some(PathBuf::from(
                    args.next()
                        .ok_or(crate::cli::Error::MissingValue("--root"))?,
                ));
            }
            Some("--first-run") => first_run = true,
            _ => return Err(crate::cli::Error::UnknownOption(arg)),
        }
    }
    let bot = bot.ok_or(crate::cli::Error::MissingValue("--bot"))?;
    Ok(crate::cli::Parsed::BotPreamble(PreambleOptions {
        bot,
        first_run,
        root,
    }))
}

fn parse_bot_slug(arg: Option<OsString>) -> Result<BotSlug, crate::cli::Error> {
    let raw = arg
        .ok_or(crate::cli::Error::MissingValue("--bot"))?
        .into_string()
        .map_err(|_| crate::cli::Error::NotUtf8("--bot"))?;
    BotSlug::parse(&raw).map_err(|_| crate::cli::Error::InvalidBotSlug(raw))
}

/// MCP handler backed by a single coordinator bot's home directory.
pub(crate) struct BotHandler {
    home: BotHome,
}

impl BotHandler {
    pub(crate) fn new(home: BotHome) -> Self {
        Self { home }
    }
}

impl Handler for BotHandler {
    fn instructions(&mut self) -> Option<String> {
        Some(
            "Coordinator bot tools for this bot's home folder and SQLite work store. \
             Track ongoing work in items (`bot_item_*`), surface owner decisions via \
             `needs_you` with a concise question (`<= 140` chars), register one-shot waits \
             (`bot_wait_pr`, `bot_wait_at`) when waiting on external events, manage recurring \
             triggers (`bot_schedule_*`), record proactive suggestions (`bot_suggest`), and \
             retire outdated facts (`bot_memory_forget`)."
                .to_owned(),
        )
    }

    fn tools(&mut self) -> Vec<Tool> {
        schema::tool_definitions()
    }

    fn call(&mut self, call: Call) -> Result<ToolResult, UnknownTool> {
        let args = &call.arguments;
        match call.name.as_str() {
            HOME_READ => Ok(self.home_read()),
            ITEM_ADD => Ok(self.item_add(args)),
            ITEM_LIST => Ok(self.item_list(args)),
            ITEM_SHOW => Ok(self.item_show(args)),
            ITEM_SET => Ok(self.item_set(args)),
            ITEM_COMMENT => Ok(self.item_comment(args)),
            ITEM_LINK => Ok(self.item_link(args)),
            WAIT_PR => Ok(self.wait_pr(args)),
            WAIT_AT => Ok(self.wait_at(args)),
            WAIT_LIST => Ok(self.wait_list(args)),
            WAIT_CANCEL => Ok(self.wait_cancel(args)),
            SCHEDULE_LIST => Ok(self.schedule_list()),
            SCHEDULE_CREATE => Ok(self.schedule_create(args)),
            SCHEDULE_TOGGLE => Ok(self.schedule_toggle(args)),
            SCHEDULE_DELETE => Ok(self.schedule_delete(args)),
            SUGGEST => Ok(self.suggest(args)),
            MEMORY_FORGET => Ok(self.memory_forget(args)),
            _ => Err(UnknownTool),
        }
    }
}

impl BotHandler {
    fn open_store(&self) -> Result<sheprd_bots::Store, ToolResult> {
        self.home
            .store()
            .map_err(|error| ToolResult::error(format!("Cannot open bot store: {error}")))
    }

    fn home_read(&self) -> ToolResult {
        let config = match self.home.read_config() {
            Ok(config) => config,
            Err(error) => return ToolResult::error(format!("Cannot read bot.toml: {error}")),
        };
        let soul = match self.home.read_soul() {
            Ok(soul) => soul,
            Err(error) => return ToolResult::error(format!("Cannot read SOUL.md: {error}")),
        };
        let memory = match self.home.read_memory() {
            Ok(memory) => cap_memory_index(&memory, MEMORY_INDEX_LINE_CAP),
            Err(error) => return ToolResult::error(format!("Cannot read MEMORY.md: {error}")),
        };
        let topics: Vec<String> = match self.home.list_topics() {
            Ok(topics) => topics.into_iter().map(|(name, _)| name).collect(),
            Err(error) => return ToolResult::error(format!("Cannot list topics: {error}")),
        };
        json_result(&json!({
            "config": config,
            "soul": soul,
            "memory": memory,
            "topics": topics,
        }))
    }

    fn item_add(&self, args: &Map<String, Value>) -> ToolResult {
        let title = match required_text(args, "title", MAX_SHORT_TEXT_BYTES) {
            Ok(title) => title,
            Err(error) => return error,
        };
        let description = match optional_text(args, "description", MAX_LONG_TEXT_BYTES) {
            Ok(value) => value.unwrap_or_default(),
            Err(error) => return error,
        };
        let done_means = match optional_text(args, "done_means", MAX_LONG_TEXT_BYTES) {
            Ok(value) => value.unwrap_or_default(),
            Err(error) => return error,
        };
        let status = match optional_status(args, "status") {
            Ok(status) => status.unwrap_or(ItemStatus::Planned),
            Err(error) => return error,
        };
        let origin = match optional_origin(args, "origin") {
            Ok(origin) => origin.unwrap_or_default(),
            Err(error) => return error,
        };
        let thread_id = match optional_uuid(args, "thread_id") {
            Ok(id) => id,
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        let new_item = NewItem {
            title,
            description,
            done_means,
            status,
            origin,
            thread_id,
        };
        match store.add_item(new_item, unix_now()) {
            Ok(item) => json_result(&item),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn item_list(&self, args: &Map<String, Value>) -> ToolResult {
        let include_closed = match optional_bool(args, "include_closed") {
            Ok(value) => value.unwrap_or(false),
            Err(error) => return error,
        };
        let limit = match optional_positive_usize(args, "limit") {
            Ok(value) => value.unwrap_or(DEFAULT_ITEM_LIST_LIMIT),
            Err(error) => return error,
        };
        let store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.list_items(include_closed, limit) {
            Ok(items) => json_result(&json!({ "items": items })),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn item_show(&self, args: &Map<String, Value>) -> ToolResult {
        let number = match required_positive_i64(args, "number") {
            Ok(number) => number,
            Err(error) => return error,
        };
        let store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        let item = match store.get_item(number) {
            Ok(item) => item,
            Err(error) => return ToolResult::error(error.to_string()),
        };
        let events = match store.list_item_events(number, MAX_ITEM_EVENTS) {
            Ok(events) => events,
            Err(error) => return ToolResult::error(error.to_string()),
        };
        let links = item.links.clone();
        json_result(&json!({
            "item": item,
            "links": links,
            "events": events,
        }))
    }

    fn item_set(&self, args: &Map<String, Value>) -> ToolResult {
        let number = match required_positive_i64(args, "number") {
            Ok(number) => number,
            Err(error) => return error,
        };
        let status = match optional_status(args, "status") {
            Ok(status) => status,
            Err(error) => return error,
        };
        let comment = match optional_text(args, "comment", MAX_LONG_TEXT_BYTES) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let ask = match optional_text(args, "ask", MAX_SHORT_TEXT_BYTES) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let options = match optional_string_list(args, "options", MAX_QUESTION_OPTIONS) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let recommended = match optional_usize(args, "recommended") {
            Ok(value) => value,
            Err(error) => return error,
        };
        let wait_note = match optional_text(args, "wait_note", MAX_LONG_TEXT_BYTES) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let close_note = match optional_text(args, "close_note", MAX_LONG_TEXT_BYTES) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let expected_version = match optional_positive_i64(args, "expected_version") {
            Ok(value) => value,
            Err(error) => return error,
        };

        let question = match (ask, options, recommended) {
            (Some(ask), options, recommended) => {
                let q = ItemQuestion {
                    ask,
                    options: options.unwrap_or_default(),
                    recommended,
                };
                if let Err(error) = q.validate() {
                    return ToolResult::error(error.to_string());
                }
                Some(q)
            }
            (None, Some(_), _) | (None, _, Some(_)) => {
                return ToolResult::error("`options` and `recommended` require `ask`.");
            }
            (None, None, None) => None,
        };

        if status.is_none()
            && comment.is_none()
            && question.is_none()
            && wait_note.is_none()
            && close_note.is_none()
        {
            return ToolResult::error(
                "Provide at least one field to update (`status`, `comment`, `ask`, `wait_note`, or `close_note`).",
            );
        }

        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        if status == Some(ItemStatus::NeedsYou) && question.is_none() {
            match store.get_item(number) {
                Ok(current) if current.question.is_none() => {
                    return ToolResult::error("Setting status to `needs_you` requires `ask`.");
                }
                Ok(_) => {}
                Err(error) => return ToolResult::error(error.to_string()),
            }
        }
        let update = ItemUpdate {
            status,
            comment,
            question,
            wait_note,
            close_note,
            snoozed_until: None,
            expected_version,
        };
        match store.update_item(number, update, ItemActor::Bot, unix_now()) {
            Ok(item) => json_result(&item),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn item_comment(&self, args: &Map<String, Value>) -> ToolResult {
        let number = match required_positive_i64(args, "number") {
            Ok(number) => number,
            Err(error) => return error,
        };
        let text = match required_text(args, "text", MAX_LONG_TEXT_BYTES) {
            Ok(text) => text,
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.comment_item(number, ItemActor::Bot, &text, unix_now()) {
            Ok(event) => json_result(&event),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn item_link(&self, args: &Map<String, Value>) -> ToolResult {
        let number = match required_positive_i64(args, "number") {
            Ok(number) => number,
            Err(error) => return error,
        };
        let kind_str = match required_text(args, "kind", 64) {
            Ok(kind) => kind,
            Err(error) => return error,
        };
        let kind = match ItemLinkKind::from_str(&kind_str) {
            Ok(kind) => kind,
            Err(error) => return ToolResult::error(error.to_string()),
        };
        let target = match required_text(args, "target", MAX_LINK_TARGET_BYTES) {
            Ok(target) => target,
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.link_item(number, kind, &target, unix_now()) {
            Ok(()) => json_result(&json!({
                "ok": true,
                "item_number": number,
                "kind": kind,
                "target": target,
            })),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn wait_pr(&self, args: &Map<String, Value>) -> ToolResult {
        let name = match required_text(args, "name", MAX_SHORT_TEXT_BYTES) {
            Ok(name) => name,
            Err(error) => return error,
        };
        let repo = match required_repo(args, "repo") {
            Ok(repo) => repo,
            Err(error) => return error,
        };
        let number = match required_positive_u64(args, "number") {
            Ok(number) => number,
            Err(error) => return error,
        };
        let prompt = match required_text(args, "prompt", MAX_LONG_TEXT_BYTES) {
            Ok(prompt) => prompt,
            Err(error) => return error,
        };
        let item_number = match optional_positive_i64(args, "item_number") {
            Ok(value) => value,
            Err(error) => return error,
        };
        let now = unix_now();
        let deadline_at = match optional_timestamp(args, "deadline_at") {
            Ok(Some(ts)) => Some(ts),
            Ok(None) => Some(now.saturating_add(DEFAULT_PR_WAIT_DEADLINE_SECS)),
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        if let Some(item_num) = item_number
            && let Err(error) = store.get_item(item_num)
        {
            return ToolResult::error(error.to_string());
        }
        let wait = NewWait {
            name,
            kind: WaitKind::Pr { repo, number },
            prompt,
            item_number,
            thread_id: None,
            deadline_at,
        };
        match store.add_wait(wait, now) {
            Ok(wait) => json_result(&wait),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn wait_at(&self, args: &Map<String, Value>) -> ToolResult {
        let name = match required_text(args, "name", MAX_SHORT_TEXT_BYTES) {
            Ok(name) => name,
            Err(error) => return error,
        };
        let fire_at = match required_timestamp(args, "fire_at") {
            Ok(ts) => ts,
            Err(error) => return error,
        };
        let prompt = match required_text(args, "prompt", MAX_LONG_TEXT_BYTES) {
            Ok(prompt) => prompt,
            Err(error) => return error,
        };
        let item_number = match optional_positive_i64(args, "item_number") {
            Ok(value) => value,
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        if let Some(item_num) = item_number
            && let Err(error) = store.get_item(item_num)
        {
            return ToolResult::error(error.to_string());
        }
        let wait = NewWait {
            name,
            kind: WaitKind::At { fire_at },
            prompt,
            item_number,
            thread_id: None,
            deadline_at: None,
        };
        match store.add_wait(wait, unix_now()) {
            Ok(wait) => json_result(&wait),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn wait_list(&self, args: &Map<String, Value>) -> ToolResult {
        let active_only = match optional_bool(args, "active_only") {
            Ok(value) => value.unwrap_or(true),
            Err(error) => return error,
        };
        let store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.list_waits(active_only) {
            Ok(waits) => json_result(&json!({ "waits": waits })),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn wait_cancel(&self, args: &Map<String, Value>) -> ToolResult {
        let id = match required_uuid(args, "id") {
            Ok(id) => id,
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.cancel_wait(id) {
            Ok(()) => json_result(&json!({ "canceled": true, "id": id })),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn schedule_list(&self) -> ToolResult {
        let store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.list_triggers() {
            Ok(schedules) => json_result(&json!({ "schedules": schedules })),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn schedule_create(&self, args: &Map<String, Value>) -> ToolResult {
        let name = match required_text(args, "name", MAX_SHORT_TEXT_BYTES) {
            Ok(name) => name,
            Err(error) => return error,
        };
        let schedule = match required_schedule(args, "schedule") {
            Ok(schedule) => schedule,
            Err(error) => return error,
        };
        let prompt = match required_text(args, "prompt", MAX_LONG_TEXT_BYTES) {
            Ok(prompt) => prompt,
            Err(error) => return error,
        };
        let precheck = match optional_text(args, "precheck", MAX_LINK_TARGET_BYTES) {
            Ok(value) => value.and_then(|s| (!s.trim().is_empty()).then_some(s)),
            Err(error) => return error,
        };
        let enabled = match optional_bool(args, "enabled") {
            Ok(value) => value.unwrap_or(true),
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        let trigger = NewTrigger {
            name,
            schedule,
            prompt,
            precheck,
            thread_id: None,
            enabled,
        };
        match store.add_trigger(trigger, unix_now()) {
            Ok(trigger) => json_result(&trigger),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn schedule_toggle(&self, args: &Map<String, Value>) -> ToolResult {
        let id = match required_uuid(args, "id") {
            Ok(id) => id,
            Err(error) => return error,
        };
        let enabled = match required_bool(args, "enabled") {
            Ok(enabled) => enabled,
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.set_trigger_enabled(id, enabled, unix_now()) {
            Ok(trigger) => json_result(&trigger),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn schedule_delete(&self, args: &Map<String, Value>) -> ToolResult {
        let id = match required_uuid(args, "id") {
            Ok(id) => id,
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        match store.delete_trigger(id) {
            Ok(()) => json_result(&json!({ "deleted": true, "id": id })),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn suggest(&self, args: &Map<String, Value>) -> ToolResult {
        let title = match required_text(args, "title", MAX_SHORT_TEXT_BYTES) {
            Ok(title) => title,
            Err(error) => return error,
        };
        let why = match required_text(args, "why", MAX_LONG_TEXT_BYTES) {
            Ok(why) => why,
            Err(error) => return error,
        };
        let ask = match required_text(args, "ask", MAX_LONG_TEXT_BYTES) {
            Ok(ask) => ask,
            Err(error) => return error,
        };
        let link = match optional_text(args, "link", MAX_LINK_TARGET_BYTES) {
            Ok(value) => value.and_then(|s| (!s.trim().is_empty()).then_some(s)),
            Err(error) => return error,
        };
        let mut store = match self.open_store() {
            Ok(store) => store,
            Err(error) => return error,
        };
        let suggestion = NewSuggestion {
            title,
            why,
            ask,
            link,
        };
        match store.add_suggestion(suggestion, unix_now()) {
            Ok(suggestion) => json_result(&suggestion),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }

    fn memory_forget(&self, args: &Map<String, Value>) -> ToolResult {
        let query = match required_text(args, "query", MAX_SHORT_TEXT_BYTES) {
            Ok(query) => query,
            Err(error) => return error,
        };
        match self.home.forget_memory(&query) {
            Ok(removed) => json_result(&json!({
                "removed": removed,
                "count": removed.len(),
            })),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }
}

fn json_result<T: Serialize>(value: &T) -> ToolResult {
    match serde_json::to_string_pretty(value) {
        Ok(text) => ToolResult::text(text),
        Err(error) => ToolResult::error(format!("Could not encode tool result: {error}")),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
