//! SQLite WAL store (`items.sqlite3`) inside a bot's home folder.

use crate::{
    BackgroundRun, BackgroundRunKind, Error, Item, ItemActor, ItemEvent, ItemLink, ItemLinkKind,
    ItemQuestion, ItemStatus, ItemUpdate, NewItem, NewSuggestion, NewTrigger, NewWait, Origin,
    Result, Suggestion, SuggestionState, Trigger, TriggerSchedule, Wait, WaitKind, WaitState,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::{path::Path, str::FromStr, time::Duration};
use uuid::Uuid;

/// Current SQLite schema version for `items.sqlite3`.
pub const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS items (
    number INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    done_means TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL,
    origin_json TEXT NOT NULL,
    thread_id TEXT,
    question_json TEXT,
    wait_note TEXT,
    close_note TEXT,
    snoozed_until INTEGER,
    version INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    closed_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_items_status ON items(status, updated_at DESC);

CREATE TABLE IF NOT EXISTS item_links (
    item_number INTEGER NOT NULL,
    kind TEXT NOT NULL,
    target TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (item_number, kind, target),
    FOREIGN KEY (item_number) REFERENCES items(number) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS item_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    item_number INTEGER NOT NULL,
    actor_json TEXT NOT NULL,
    kind TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    FOREIGN KEY (item_number) REFERENCES items(number) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_item_events_item ON item_events(item_number, id);

CREATE TABLE IF NOT EXISTS suggestions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    why TEXT NOT NULL,
    ask TEXT NOT NULL,
    link TEXT,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_suggestions_state ON suggestions(state, updated_at DESC);

CREATE TABLE IF NOT EXISTS triggers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    schedule_json TEXT NOT NULL,
    prompt TEXT NOT NULL,
    precheck TEXT,
    thread_id TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_run_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS waits (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind_json TEXT NOT NULL,
    prompt TEXT NOT NULL,
    item_number INTEGER,
    thread_id TEXT,
    deadline_at INTEGER,
    baseline_json TEXT,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    fired_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_waits_state ON waits(state, created_at ASC);

CREATE TABLE IF NOT EXISTS background_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    ref_id TEXT,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    ok INTEGER NOT NULL DEFAULT 0,
    summary TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_bg_runs_kind ON background_runs(kind, started_at DESC);
";

/// History buckets of suggestions for Look-around feedback loops.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SuggestionHistory {
    pub open: Vec<String>,
    pub accepted: Vec<String>,
    pub dismissed: Vec<String>,
}

/// Persistent SQLite store for one bot's items, suggestions, triggers, waits, and background runs.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open or initialize `items.sqlite3` in WAL mode with foreign keys enabled.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute_batch(SCHEMA)?;
        let existing: Option<String> = tx
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(raw) = existing {
            let found = raw
                .parse::<i64>()
                .map_err(|_| Error::Schema { found: -1 })?;
            if found > SCHEMA_VERSION {
                return Err(Error::Schema { found });
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema', ?1)",
            params![SCHEMA_VERSION.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Create a new work item and record its `created` event.
    pub fn add_item(&mut self, input: NewItem, now: i64) -> Result<Item> {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(Error::InvalidInput("item title cannot be empty".to_owned()));
        }
        let origin_json = serde_json::to_string(&input.origin)?;
        let thread = input.thread_id.map(|u| u.to_string());
        let closed_at = input.status.is_closed().then_some(now);
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO items (title, description, done_means, status, origin_json, thread_id, version, created_at, updated_at, closed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7, ?8)",
            params![
                title,
                input.description.trim(),
                input.done_means.trim(),
                input.status.as_str(),
                origin_json,
                thread,
                now,
                closed_at
            ],
        )?;
        let number = tx.last_insert_rowid();
        let actor_json = serde_json::to_string(&ItemActor::Bot)?;
        tx.execute(
            "INSERT INTO item_events (item_number, actor_json, kind, body, created_at)
             VALUES (?1, ?2, 'created', ?3, ?4)",
            params![number, actor_json, title, now],
        )?;
        tx.commit()?;
        self.get_item(number)
    }

    /// Read a single item with its attached links.
    pub fn get_item(&self, number: i64) -> Result<Item> {
        let mut item = self
            .conn
            .query_row(
                "SELECT number, title, description, done_means, status, origin_json, thread_id,
                        question_json, wait_note, close_note, snoozed_until, version,
                        created_at, updated_at, closed_at
                 FROM items WHERE number = ?1",
                params![number],
                row_to_item,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("item #{number}")))?;
        item.links = self.list_item_links(number)?;
        Ok(item)
    }

    /// List items, optionally including closed (`done`/`canceled`) ones, newest updated first.
    pub fn list_items(&self, include_closed: bool, limit: usize) -> Result<Vec<Item>> {
        let sql = if include_closed {
            "SELECT number, title, description, done_means, status, origin_json, thread_id,
                    question_json, wait_note, close_note, snoozed_until, version,
                    created_at, updated_at, closed_at
             FROM items ORDER BY updated_at DESC, number DESC LIMIT ?1"
        } else {
            "SELECT number, title, description, done_means, status, origin_json, thread_id,
                    question_json, wait_note, close_note, snoozed_until, version,
                    created_at, updated_at, closed_at
             FROM items WHERE status NOT IN ('done', 'canceled')
             ORDER BY CASE status WHEN 'needs_you' THEN 0 WHEN 'working' THEN 1 WHEN 'waiting' THEN 2 ELSE 3 END,
                      updated_at DESC, number DESC
             LIMIT ?1"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![limit.clamp(1, 200) as i64], row_to_item)?;
        let mut items = Vec::new();
        for row in rows {
            let mut item = row?;
            item.links = self.list_item_links(item.number)?;
            items.push(item);
        }
        Ok(items)
    }

    /// Count active (non-snoozed) `NeedsYou` items at timestamp `now`.
    pub fn needs_you_count(&self, now: i64) -> Result<usize> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM items
             WHERE status = 'needs_you' AND (snoozed_until IS NULL OR snoozed_until <= ?1)",
            params![now],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    /// Update an item's status, question, wait note, snooze, or close note with optional version check.
    pub fn update_item(
        &mut self,
        number: i64,
        update: ItemUpdate,
        actor: ItemActor,
        now: i64,
    ) -> Result<Item> {
        if let Some(ref question) = update.question {
            question.validate()?;
        }
        let current = self.get_item(number)?;
        if let Some(expected) = update.expected_version
            && current.version != expected
        {
            return Err(Error::Conflict(format!(
                "item #{number} version mismatch: expected {expected}, found {}",
                current.version
            )));
        }

        let next_status = update.status.unwrap_or(current.status);
        let next_question = if update.question.is_some() {
            update.question
        } else if next_status == ItemStatus::NeedsYou {
            current.question
        } else {
            None
        };
        let next_wait_note = if update.wait_note.is_some() {
            update.wait_note
        } else if next_status == ItemStatus::Waiting {
            current.wait_note
        } else {
            None
        };
        let next_close_note = update.close_note.or(current.close_note);
        let next_snoozed = match update.snoozed_until {
            Some(v) => v,
            None if update.status.is_some() || update.comment.is_some() => None,
            None => current.snoozed_until,
        };
        let next_closed_at = if next_status.is_closed() {
            current.closed_at.or(Some(now))
        } else {
            None
        };
        let question_json = next_question
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let next_version = current.version + 1;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE items
             SET status = ?1, question_json = ?2, wait_note = ?3, close_note = ?4,
                 snoozed_until = ?5, version = ?6, updated_at = ?7, closed_at = ?8
             WHERE number = ?9",
            params![
                next_status.as_str(),
                question_json,
                next_wait_note,
                next_close_note,
                next_snoozed,
                next_version,
                now,
                next_closed_at,
                number
            ],
        )?;
        let actor_json = serde_json::to_string(&actor)?;
        if update.status.is_some() && next_status != current.status {
            tx.execute(
                "INSERT INTO item_events (item_number, actor_json, kind, body, created_at)
                 VALUES (?1, ?2, 'status', ?3, ?4)",
                params![number, actor_json, next_status.as_str(), now],
            )?;
        }
        if let Some(comment) = update.comment
            && !comment.trim().is_empty()
        {
            tx.execute(
                "INSERT INTO item_events (item_number, actor_json, kind, body, created_at)
                 VALUES (?1, ?2, 'comment', ?3, ?4)",
                params![number, actor_json, comment.trim(), now],
            )?;
        }
        tx.commit()?;
        self.get_item(number)
    }

    /// Record an owner's answer to a `NeedsYou` item and move it back to `Working`.
    pub fn answer_item(&mut self, number: i64, answer: &str, now: i64) -> Result<Item> {
        let trimmed = answer.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidInput("answer cannot be empty".to_owned()));
        }
        self.update_item(
            number,
            ItemUpdate {
                status: Some(ItemStatus::Working),
                comment: Some(trimmed.to_owned()),
                question: None,
                wait_note: None,
                close_note: None,
                snoozed_until: Some(None),
                expected_version: None,
            },
            ItemActor::Owner,
            now,
        )
    }

    /// Append a comment event to an item without changing its status.
    pub fn comment_item(
        &mut self,
        number: i64,
        actor: ItemActor,
        body: &str,
        now: i64,
    ) -> Result<ItemEvent> {
        let trimmed = body.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidInput("comment cannot be empty".to_owned()));
        }
        let _ = self.get_item(number)?;
        let actor_json = serde_json::to_string(&actor)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO item_events (item_number, actor_json, kind, body, created_at)
             VALUES (?1, ?2, 'comment', ?3, ?4)",
            params![number, actor_json, trimmed, now],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE items SET version = version + 1, updated_at = ?1, snoozed_until = NULL WHERE number = ?2",
            params![now, number],
        )?;
        tx.commit()?;
        Ok(ItemEvent {
            id,
            item_number: number,
            actor,
            kind: "comment".to_owned(),
            body: trimmed.to_owned(),
            created_at: now,
        })
    }

    /// Attach a deduplicated link to an item.
    pub fn link_item(
        &mut self,
        number: i64,
        kind: ItemLinkKind,
        target: &str,
        now: i64,
    ) -> Result<()> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidInput(
                "link target cannot be empty".to_owned(),
            ));
        }
        let _ = self.get_item(number)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO item_links (item_number, kind, target, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![number, kind.as_str(), trimmed, now],
        )?;
        Ok(())
    }

    /// List links on one item.
    pub fn list_item_links(&self, number: i64) -> Result<Vec<ItemLink>> {
        let mut stmt = self.conn.prepare(
            "SELECT kind, target, created_at FROM item_links WHERE item_number = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![number], |r| {
            let kind_str: String = r.get(0)?;
            let target: String = r.get(1)?;
            let created_at: i64 = r.get(2)?;
            Ok((kind_str, target, created_at))
        })?;
        let mut links = Vec::new();
        for row in rows {
            let (kind_str, target, created_at) = row?;
            links.push(ItemLink {
                kind: ItemLinkKind::from_str(&kind_str)?,
                target,
                created_at,
            });
        }
        Ok(links)
    }

    /// List chronological events on one item.
    pub fn list_item_events(&self, number: i64, limit: usize) -> Result<Vec<ItemEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, item_number, actor_json, kind, body, created_at
             FROM item_events WHERE item_number = ?1 ORDER BY id ASC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![number, limit.clamp(1, 500) as i64], |r| {
            let id: i64 = r.get(0)?;
            let item_number: i64 = r.get(1)?;
            let actor_json: String = r.get(2)?;
            let kind: String = r.get(3)?;
            let body: String = r.get(4)?;
            let created_at: i64 = r.get(5)?;
            Ok((id, item_number, actor_json, kind, body, created_at))
        })?;
        let mut events = Vec::new();
        for row in rows {
            let (id, item_number, actor_json, kind, body, created_at) = row?;
            let actor: ItemActor = serde_json::from_str(&actor_json)?;
            events.push(ItemEvent {
                id,
                item_number,
                actor,
                kind,
                body,
                created_at,
            });
        }
        Ok(events)
    }

    /// Add a proactive Look-around suggestion (deduplicates open suggestions with identical title).
    pub fn add_suggestion(&mut self, input: NewSuggestion, now: i64) -> Result<Suggestion> {
        let title = input.title.trim();
        let why = input.why.trim();
        let ask = input.ask.trim();
        if title.is_empty() || ask.is_empty() {
            return Err(Error::InvalidInput(
                "suggestion title and ask are required".to_owned(),
            ));
        }
        if let Some(existing_id) = self
            .conn
            .query_row(
                "SELECT id FROM suggestions WHERE state = 'open' AND lower(title) = lower(?1)",
                params![title],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            self.conn.execute(
                "UPDATE suggestions SET why = ?1, ask = ?2, link = ?3, updated_at = ?4 WHERE id = ?5",
                params![why, ask, input.link, now, existing_id],
            )?;
            let id = Uuid::parse_str(&existing_id)
                .map_err(|e| Error::InvalidInput(format!("corrupt suggestion id: {e}")))?;
            return self.get_suggestion(id);
        }
        let id = Uuid::new_v4();
        self.conn.execute(
            "INSERT INTO suggestions (id, title, why, ask, link, state, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'open', ?6, ?6)",
            params![id.to_string(), title, why, ask, input.link, now],
        )?;
        self.get_suggestion(id)
    }

    pub fn get_suggestion(&self, id: Uuid) -> Result<Suggestion> {
        self.conn
            .query_row(
                "SELECT id, title, why, ask, link, state, created_at, updated_at
                 FROM suggestions WHERE id = ?1",
                params![id.to_string()],
                row_to_suggestion,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("suggestion {id}")))
    }

    pub fn list_suggestions(
        &self,
        state: Option<SuggestionState>,
        limit: usize,
    ) -> Result<Vec<Suggestion>> {
        let limit = limit.clamp(1, 200) as i64;
        let mut out = Vec::new();
        if let Some(st) = state {
            let mut stmt = self.conn.prepare(
                "SELECT id, title, why, ask, link, state, created_at, updated_at
                 FROM suggestions WHERE state = ?1 ORDER BY updated_at DESC LIMIT ?2",
            )?;
            for row in stmt.query_map(params![st.as_str(), limit], row_to_suggestion)? {
                out.push(row?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, title, why, ask, link, state, created_at, updated_at
                 FROM suggestions ORDER BY updated_at DESC LIMIT ?1",
            )?;
            for row in stmt.query_map(params![limit], row_to_suggestion)? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn set_suggestion_state(
        &mut self,
        id: Uuid,
        state: SuggestionState,
        now: i64,
    ) -> Result<Suggestion> {
        let changed = self.conn.execute(
            "UPDATE suggestions SET state = ?1, updated_at = ?2 WHERE id = ?3",
            params![state.as_str(), now, id.to_string()],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(format!("suggestion {id}")));
        }
        self.get_suggestion(id)
    }

    /// Recent open, accepted, and dismissed titles for Look-around feedback.
    pub fn suggestion_history(&self, limit_per_bucket: usize) -> Result<SuggestionHistory> {
        let open = self
            .list_suggestions(Some(SuggestionState::Open), limit_per_bucket)?
            .into_iter()
            .map(|s| s.title)
            .collect();
        let accepted = self
            .list_suggestions(Some(SuggestionState::Accepted), limit_per_bucket)?
            .into_iter()
            .map(|s| s.title)
            .collect();
        let dismissed = self
            .list_suggestions(Some(SuggestionState::Dismissed), limit_per_bucket)?
            .into_iter()
            .map(|s| s.title)
            .collect();
        Ok(SuggestionHistory {
            open,
            accepted,
            dismissed,
        })
    }

    /// Create a recurring bot trigger.
    pub fn add_trigger(&mut self, input: NewTrigger, now: i64) -> Result<Trigger> {
        let name = input.name.trim();
        let prompt = input.prompt.trim();
        if name.is_empty() || prompt.is_empty() {
            return Err(Error::InvalidInput(
                "trigger name and prompt are required".to_owned(),
            ));
        }
        let id = Uuid::new_v4();
        let schedule_json = serde_json::to_string(&input.schedule)?;
        let thread = input.thread_id.map(|u| u.to_string());
        self.conn.execute(
            "INSERT INTO triggers (id, name, schedule_json, prompt, precheck, thread_id, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id.to_string(),
                name,
                schedule_json,
                prompt,
                input.precheck,
                thread,
                i64::from(input.enabled),
                now
            ],
        )?;
        self.get_trigger(id)
    }

    pub fn get_trigger(&self, id: Uuid) -> Result<Trigger> {
        self.conn
            .query_row(
                "SELECT id, name, schedule_json, prompt, precheck, thread_id, enabled, last_run_at, created_at, updated_at
                 FROM triggers WHERE id = ?1",
                params![id.to_string()],
                row_to_trigger,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("trigger {id}")))
    }

    pub fn list_triggers(&self) -> Result<Vec<Trigger>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, schedule_json, prompt, precheck, thread_id, enabled, last_run_at, created_at, updated_at
             FROM triggers ORDER BY name ASC",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map([], row_to_trigger)? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_trigger_enabled(&mut self, id: Uuid, enabled: bool, now: i64) -> Result<Trigger> {
        let changed = self.conn.execute(
            "UPDATE triggers SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(enabled), now, id.to_string()],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(format!("trigger {id}")));
        }
        self.get_trigger(id)
    }

    pub fn mark_trigger_ran(&mut self, id: Uuid, ran_at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE triggers SET last_run_at = ?1, updated_at = ?1 WHERE id = ?2",
            params![ran_at, id.to_string()],
        )?;
        Ok(())
    }

    pub fn delete_trigger(&mut self, id: Uuid) -> Result<()> {
        let changed = self.conn.execute(
            "DELETE FROM triggers WHERE id = ?1",
            params![id.to_string()],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(format!("trigger {id}")));
        }
        Ok(())
    }

    /// Register a one-shot wait (`wait_pr` or `wait_at`).
    pub fn add_wait(&mut self, input: NewWait, now: i64) -> Result<Wait> {
        let name = input.name.trim();
        let prompt = input.prompt.trim();
        if name.is_empty() || prompt.is_empty() {
            return Err(Error::InvalidInput(
                "wait name and prompt are required".to_owned(),
            ));
        }
        let id = Uuid::new_v4();
        let kind_json = serde_json::to_string(&input.kind)?;
        let thread = input.thread_id.map(|u| u.to_string());
        self.conn.execute(
            "INSERT INTO waits (id, name, kind_json, prompt, item_number, thread_id, deadline_at, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8)",
            params![
                id.to_string(),
                name,
                kind_json,
                prompt,
                input.item_number,
                thread,
                input.deadline_at,
                now
            ],
        )?;
        if let Some(item_num) = input.item_number {
            let _ = self.link_item(item_num, ItemLinkKind::Wait, &id.to_string(), now);
        }
        self.get_wait(id)
    }

    pub fn get_wait(&self, id: Uuid) -> Result<Wait> {
        self.conn
            .query_row(
                "SELECT id, name, kind_json, prompt, item_number, thread_id, deadline_at, baseline_json, state, created_at, fired_at
                 FROM waits WHERE id = ?1",
                params![id.to_string()],
                row_to_wait,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("wait {id}")))
    }

    pub fn list_waits(&self, active_only: bool) -> Result<Vec<Wait>> {
        let sql = if active_only {
            "SELECT id, name, kind_json, prompt, item_number, thread_id, deadline_at, baseline_json, state, created_at, fired_at
             FROM waits WHERE state = 'active' ORDER BY created_at ASC"
        } else {
            "SELECT id, name, kind_json, prompt, item_number, thread_id, deadline_at, baseline_json, state, created_at, fired_at
             FROM waits ORDER BY created_at DESC LIMIT 100"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mut out = Vec::new();
        for row in stmt.query_map([], row_to_wait)? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_wait_baseline(&mut self, id: Uuid, baseline_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE waits SET baseline_json = ?1 WHERE id = ?2",
            params![baseline_json, id.to_string()],
        )?;
        Ok(())
    }

    pub fn mark_wait_fired(&mut self, id: Uuid, fired_at: i64) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE waits SET state = 'fired', fired_at = ?1 WHERE id = ?2 AND state = 'active'",
            params![fired_at, id.to_string()],
        )?;
        if changed == 0 {
            return Err(Error::Conflict(format!("wait {id} is no longer active")));
        }
        Ok(())
    }

    pub fn cancel_wait(&mut self, id: Uuid) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE waits SET state = 'canceled' WHERE id = ?1 AND state = 'active'",
            params![id.to_string()],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(format!("active wait {id}")));
        }
        Ok(())
    }

    /// Record a completed or started background run (`dream`, `look_around`, `trigger`, `wait`).
    pub fn record_background_run(
        &mut self,
        kind: BackgroundRunKind,
        ref_id: Option<&str>,
        started_at: i64,
        finished_at: Option<i64>,
        ok: bool,
        summary: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO background_runs (kind, ref_id, started_at, finished_at, ok, summary)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                kind.as_str(),
                ref_id,
                started_at,
                finished_at,
                i64::from(ok),
                summary
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn recent_background_runs(
        &self,
        kind: Option<BackgroundRunKind>,
        limit: usize,
    ) -> Result<Vec<BackgroundRun>> {
        let limit = limit.clamp(1, 100) as i64;
        let mut out = Vec::new();
        if let Some(k) = kind {
            let mut stmt = self.conn.prepare(
                "SELECT id, kind, ref_id, started_at, finished_at, ok, summary
                 FROM background_runs WHERE kind = ?1 ORDER BY started_at DESC LIMIT ?2",
            )?;
            for row in stmt.query_map(params![k.as_str(), limit], row_to_bg_run)? {
                out.push(row?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, kind, ref_id, started_at, finished_at, ok, summary
                 FROM background_runs ORDER BY started_at DESC LIMIT ?1",
            )?;
            for row in stmt.query_map(params![limit], row_to_bg_run)? {
                out.push(row?);
            }
        }
        Ok(out)
    }
}

fn parse_uuid_col(raw: String, col: usize) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(&raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn parse_json_col<T: serde::de::DeserializeOwned>(raw: String, col: usize) -> rusqlite::Result<T> {
    serde_json::from_str(&raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn row_to_item(r: &Row<'_>) -> rusqlite::Result<Item> {
    let status_str: String = r.get(4)?;
    let status = ItemStatus::from_str(&status_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let origin: Origin = parse_json_col(r.get(5)?, 5)?;
    let thread_id = r
        .get::<_, Option<String>>(6)?
        .map(|s| parse_uuid_col(s, 6))
        .transpose()?;
    let question = r
        .get::<_, Option<String>>(7)?
        .map(|s| parse_json_col::<ItemQuestion>(s, 7))
        .transpose()?;
    Ok(Item {
        number: r.get(0)?,
        title: r.get(1)?,
        description: r.get(2)?,
        done_means: r.get(3)?,
        status,
        origin,
        thread_id,
        question,
        wait_note: r.get(8)?,
        close_note: r.get(9)?,
        snoozed_until: r.get(10)?,
        version: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
        closed_at: r.get(14)?,
        links: Vec::new(),
    })
}

fn row_to_suggestion(r: &Row<'_>) -> rusqlite::Result<Suggestion> {
    let state_str: String = r.get(5)?;
    let state = SuggestionState::from_str(&state_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Suggestion {
        id: parse_uuid_col(r.get(0)?, 0)?,
        title: r.get(1)?,
        why: r.get(2)?,
        ask: r.get(3)?,
        link: r.get(4)?,
        state,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

fn row_to_trigger(r: &Row<'_>) -> rusqlite::Result<Trigger> {
    let schedule: TriggerSchedule = parse_json_col(r.get(2)?, 2)?;
    let thread_id = r
        .get::<_, Option<String>>(5)?
        .map(|s| parse_uuid_col(s, 5))
        .transpose()?;
    Ok(Trigger {
        id: parse_uuid_col(r.get(0)?, 0)?,
        name: r.get(1)?,
        schedule,
        prompt: r.get(3)?,
        precheck: r.get(4)?,
        thread_id,
        enabled: r.get::<_, i64>(6)? != 0,
        last_run_at: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

fn row_to_wait(r: &Row<'_>) -> rusqlite::Result<Wait> {
    let kind: WaitKind = parse_json_col(r.get(2)?, 2)?;
    let thread_id = r
        .get::<_, Option<String>>(5)?
        .map(|s| parse_uuid_col(s, 5))
        .transpose()?;
    let state_str: String = r.get(8)?;
    let state = WaitState::from_str(&state_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Wait {
        id: parse_uuid_col(r.get(0)?, 0)?,
        name: r.get(1)?,
        kind,
        prompt: r.get(3)?,
        item_number: r.get(4)?,
        thread_id,
        deadline_at: r.get(6)?,
        baseline_json: r.get(7)?,
        state,
        created_at: r.get(9)?,
        fired_at: r.get(10)?,
    })
}

fn row_to_bg_run(r: &Row<'_>) -> rusqlite::Result<BackgroundRun> {
    let kind_str: String = r.get(1)?;
    let kind = BackgroundRunKind::from_str(&kind_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(BackgroundRun {
        id: r.get(0)?,
        kind,
        ref_id: r.get(2)?,
        started_at: r.get(3)?,
        finished_at: r.get(4)?,
        ok: r.get::<_, i64>(5)? != 0,
        summary: r.get(6)?,
    })
}
