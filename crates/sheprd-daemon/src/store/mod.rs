//! SQLite WAL persistence for `sheprd-acp daemon`.
//!
//! Stores daemon metadata (`meta`), workspaces/tabs (`sheprd_session::spaces::Spaces`),
//! durable terminal records (`terminals`), durable chat records (`chats`), and
//! bounded idempotency receipts (`command_receipts`).

mod rows;

use std::{
    path::Path,
    time::{Duration, Instant},
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sheprd_backend::TerminalId;
use sheprd_chat_protocol::{CommandId, thread::ThreadId};
use sheprd_session::spaces::{Edit, Spaces};

use crate::{
    Error, Result,
    boot::BootId,
    protocol::{ChatRecord, Reply, RunState, ShutdownKind, TerminalRecord},
};
use rows::{CHAT_COLUMNS, RawChatRow, RawTerminalRow, TERMINAL_COLUMNS};

/// Current SQLite schema version recorded in `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 2;

/// Maximum retained idempotency receipts in `command_receipts`.
pub const MAX_COMMAND_RECEIPTS: usize = 2_048;

/// Maximum automatic reboot continuations allowed per user turn before the
/// loop breaker stops auto-resuming.
pub const MAX_AUTO_RESUME_PER_TURN: u32 = 1;

const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

const META_BOOT_ID: &str = "boot_id";
const META_LAST_SHUTDOWN_KIND: &str = "last_shutdown_kind";
const META_LAST_SHUTDOWN_AT: &str = "last_shutdown_at";
const META_SPACES_VERSION: &str = "spaces_version";
const META_SPACES_JSON: &str = "spaces_json";
const META_EVENT_SEQ: &str = "event_seq";

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS terminals (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT,
    label TEXT,
    cwd TEXT NOT NULL,
    argv_json TEXT NOT NULL,
    env_json TEXT NOT NULL,
    cols INTEGER NOT NULL,
    rows INTEGER NOT NULL,
    title TEXT,
    osc7577_json TEXT,
    boot_policy TEXT NOT NULL,
    run_state TEXT NOT NULL,
    last_boot_id TEXT,
    holder_pid INTEGER,
    exit_code INTEGER,
    updated_at INTEGER NOT NULL,
    closed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS terminals_closed_boot ON terminals(closed, last_boot_id);

CREATE TABLE IF NOT EXISTS chats (
    thread_id TEXT PRIMARY KEY NOT NULL,
    endpoint_id TEXT NOT NULL,
    workspace_id TEXT,
    cwd TEXT NOT NULL,
    agent TEXT NOT NULL,
    adapter INTEGER NOT NULL,
    session_id TEXT,
    title TEXT,
    run_state TEXT NOT NULL,
    blocked_reason TEXT,
    last_tool TEXT,
    auto_continue INTEGER NOT NULL DEFAULT 1,
    auto_resume_turn_id TEXT,
    auto_resume_count INTEGER NOT NULL DEFAULT 0,
    queued_prompts_json TEXT NOT NULL DEFAULT '[]',
    last_boot_id TEXT,
    worker_pid INTEGER,
    archived INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS chats_archived_boot ON chats(archived, last_boot_id);

CREATE TABLE IF NOT EXISTS command_receipts (
    command_id TEXT PRIMARY KEY NOT NULL,
    seq INTEGER NOT NULL,
    reply_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS command_receipts_seq ON command_receipts(seq DESC, created_at DESC);
";

/// Durable SQLite WAL state store for `sheprd-acp daemon`.
#[derive(Debug)]
pub struct Store {
    connection: Connection,
}

impl Store {
    /// Opens or creates the private SQLite WAL database at `path` and migrates
    /// it to [`SCHEMA_VERSION`].
    pub fn open(path: &Path) -> Result<Self> {
        sheprd_client::private_file::prepare(path)?;
        let connection = Connection::open(path)?;
        Self::init(connection, true)
    }

    /// Opens an in-memory database migrated to [`SCHEMA_VERSION`] for tests.
    pub fn open_in_memory() -> Result<Self> {
        let connection = Connection::open_in_memory()?;
        Self::init(connection, false)
    }

    fn init(mut connection: Connection, file_backed: bool) -> Result<Self> {
        connection.set_transaction_behavior(TransactionBehavior::Immediate);
        connection.busy_timeout(BUSY_TIMEOUT)?;
        if file_backed {
            enable_wal(&connection)?;
        }
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;

        let found = query_user_version(&connection)?;
        if found > SCHEMA_VERSION {
            return Err(Error::NewerSchema {
                found,
                known: SCHEMA_VERSION,
            });
        }
        if found < SCHEMA_VERSION {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let tx_version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            if tx_version > SCHEMA_VERSION {
                return Err(Error::NewerSchema {
                    found: tx_version,
                    known: SCHEMA_VERSION,
                });
            }
            if tx_version < 1 {
                tx.execute_batch(SCHEMA_V1)?;
            }
            if tx_version < 2 {
                tx.execute_batch(
                    "ALTER TABLE terminals ADD COLUMN labels_json TEXT NOT NULL DEFAULT '{}';",
                )?;
            }
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        Ok(Self { connection })
    }

    /// Returns the database's current `PRAGMA user_version`.
    pub fn schema_version(&self) -> Result<i64> {
        Ok(query_user_version(&self.connection)?)
    }

    /// Runs `PRAGMA wal_checkpoint(TRUNCATE)` for clean daemon shutdown.
    pub fn wal_checkpoint_truncate(&self) -> Result<()> {
        let _: (i64, i64, i64) =
            self.connection
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Meta & Spaces
    // -------------------------------------------------------------------------

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let mut stmt = self
            .connection
            .prepare_cached("SELECT value FROM meta WHERE key = ?1")?;
        Ok(stmt.query_row([key], |row| row.get(0)).optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        let mut stmt = self.connection.prepare_cached(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )?;
        stmt.execute(params![key, value])?;
        Ok(())
    }

    pub fn boot_id(&self) -> Result<Option<BootId>> {
        self.get_meta(META_BOOT_ID)?.map(BootId::new).transpose()
    }

    pub fn set_boot_id(&self, boot_id: &BootId) -> Result<()> {
        self.set_meta(META_BOOT_ID, boot_id.as_str())
    }

    pub fn event_seq(&self) -> Result<u64> {
        match self.get_meta(META_EVENT_SEQ)? {
            None => Ok(0),
            Some(raw) => raw.parse::<u64>().map_err(|_| Error::InvalidState {
                field: META_EVENT_SEQ,
                value: raw,
            }),
        }
    }

    pub fn set_event_seq(&self, seq: u64) -> Result<()> {
        self.set_meta(META_EVENT_SEQ, &seq.to_string())
    }

    /// Returns `(last_shutdown_kind, last_shutdown_at)` if previously recorded.
    pub fn last_shutdown(&self) -> Result<Option<(ShutdownKind, i64)>> {
        let Some(kind_raw) = self.get_meta(META_LAST_SHUTDOWN_KIND)? else {
            return Ok(None);
        };
        let kind: ShutdownKind = kind_raw.parse()?;
        let at_raw = self
            .get_meta(META_LAST_SHUTDOWN_AT)?
            .unwrap_or_else(|| "0".to_owned());
        let at = at_raw.parse::<i64>().map_err(|_| Error::InvalidState {
            field: META_LAST_SHUTDOWN_AT,
            value: at_raw,
        })?;
        Ok(Some((kind, at)))
    }

    /// Atomically stamps the daemon's shutdown classification and timestamp.
    pub fn record_shutdown(&mut self, kind: ShutdownKind, at: i64) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![META_LAST_SHUTDOWN_KIND, kind.as_str()],
        )?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![META_LAST_SHUTDOWN_AT, at.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Convenience wrapper recording [`ShutdownKind::Graceful`].
    pub fn record_graceful_shutdown(&mut self, at: i64) -> Result<()> {
        self.record_shutdown(ShutdownKind::Graceful, at)
    }

    /// Clears the shutdown marker once a daemon instance is running live (so a
    /// subsequent sudden power loss or `SIGKILL` is detectable as unexpected).
    pub fn clear_shutdown_marker(&mut self) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM meta WHERE key IN (?1, ?2)",
            params![META_LAST_SHUTDOWN_KIND, META_LAST_SHUTDOWN_AT],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Loads `(spaces_version, Spaces)`. Returns `(0, Spaces::default())` if unset.
    pub fn load_spaces(&self) -> Result<(u64, Spaces)> {
        let version = match self.get_meta(META_SPACES_VERSION)? {
            None => 0,
            Some(raw) => raw.parse::<u64>().map_err(|_| Error::InvalidState {
                field: META_SPACES_VERSION,
                value: raw,
            })?,
        };
        let spaces = match self.get_meta(META_SPACES_JSON)? {
            None => Spaces::default(),
            Some(raw) => {
                let value: serde_json::Value = serde_json::from_str(&raw)?;
                Spaces::from_value(value)?
            }
        };
        Ok((version, spaces))
    }

    /// Persists `(version, spaces)` atomically in `meta`.
    pub fn save_spaces(&mut self, version: u64, spaces: &Spaces) -> Result<()> {
        let value = spaces.to_value()?;
        let json = serde_json::to_string(&value)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![META_SPACES_VERSION, version.to_string()],
        )?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![META_SPACES_JSON, json],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically applies `edits` to stored [`Spaces`], incrementing
    /// `spaces_version` by 1 if all edits succeed. On any error, nothing is saved.
    pub fn apply_spaces_edits(&mut self, edits: Vec<Edit>) -> Result<(u64, Spaces)> {
        let (version, mut spaces) = self.load_spaces()?;
        for edit in edits {
            spaces.apply(edit)?;
        }
        let next_version = version.saturating_add(1);
        self.save_spaces(next_version, &spaces)?;
        Ok((next_version, spaces))
    }

    // -------------------------------------------------------------------------
    // Terminals
    // -------------------------------------------------------------------------

    pub fn upsert_terminal(&self, record: &TerminalRecord) -> Result<()> {
        let argv_json = serde_json::to_string(&record.argv)?;
        let env_json = serde_json::to_string(&record.env)?;
        let labels_json = serde_json::to_string(&record.labels)?;
        let osc7577_json = record
            .osc7577
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let mut stmt = self.connection.prepare_cached(
            "INSERT INTO terminals (
                id, workspace_id, label, cwd, argv_json, env_json, cols, rows, title,
                osc7577_json, boot_policy, run_state, last_boot_id, holder_pid, exit_code,
                updated_at, closed, labels_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
            ON CONFLICT(id) DO UPDATE SET
                workspace_id = excluded.workspace_id,
                label = excluded.label,
                cwd = excluded.cwd,
                argv_json = excluded.argv_json,
                env_json = excluded.env_json,
                cols = excluded.cols,
                rows = excluded.rows,
                title = excluded.title,
                osc7577_json = excluded.osc7577_json,
                boot_policy = excluded.boot_policy,
                run_state = excluded.run_state,
                last_boot_id = excluded.last_boot_id,
                holder_pid = excluded.holder_pid,
                exit_code = excluded.exit_code,
                updated_at = excluded.updated_at,
                closed = excluded.closed,
                labels_json = excluded.labels_json",
        )?;
        stmt.execute(params![
            record.id.as_str(),
            record.workspace_id,
            record.label,
            record.cwd,
            argv_json,
            env_json,
            i64::from(record.cols),
            i64::from(record.rows),
            record.title,
            osc7577_json,
            record.boot_policy.as_str(),
            record.run_state.as_str(),
            record.last_boot_id.as_ref().map(BootId::as_str),
            record.holder_pid.map(i64::from),
            record.exit_code.map(i64::from),
            record.updated_at,
            i64::from(record.closed),
            labels_json,
        ])?;
        Ok(())
    }

    pub fn get_terminal(&self, id: &TerminalId) -> Result<Option<TerminalRecord>> {
        let mut stmt = self.connection.prepare_cached(&format!(
            "SELECT {TERMINAL_COLUMNS} FROM terminals WHERE id = ?1"
        ))?;
        let raw = stmt
            .query_row([id.as_str()], RawTerminalRow::from_row)
            .optional()?;
        raw.map(RawTerminalRow::into_record).transpose()
    }

    pub fn list_terminals(&self, include_closed: bool) -> Result<Vec<TerminalRecord>> {
        let sql = if include_closed {
            format!("SELECT {TERMINAL_COLUMNS} FROM terminals ORDER BY updated_at ASC, id ASC")
        } else {
            format!(
                "SELECT {TERMINAL_COLUMNS} FROM terminals WHERE closed = 0 \
                 ORDER BY updated_at ASC, id ASC"
            )
        };
        let mut stmt = self.connection.prepare_cached(&sql)?;
        let rows = stmt.query_map([], RawTerminalRow::from_row)?;
        collect_terminals(rows)
    }

    pub fn mark_terminal_closed(
        &self,
        id: &TerminalId,
        exit_code: Option<i32>,
        updated_at: i64,
    ) -> Result<bool> {
        let mut stmt = self.connection.prepare_cached(
            "UPDATE terminals
             SET closed = 1, run_state = ?2, exit_code = ?3, holder_pid = NULL, updated_at = ?4
             WHERE id = ?1",
        )?;
        let changed = stmt.execute(params![
            id.as_str(),
            RunState::Exited.as_str(),
            exit_code.map(i64::from),
            updated_at,
        ])?;
        Ok(changed > 0)
    }

    pub fn delete_terminal(&self, id: &TerminalId) -> Result<bool> {
        let mut stmt = self
            .connection
            .prepare_cached("DELETE FROM terminals WHERE id = ?1")?;
        Ok(stmt.execute([id.as_str()])? > 0)
    }

    /// Non-closed terminals whose `last_boot_id` matches `boot_id` (same boot:
    /// probe and reattach live detached `pty-holder` sockets).
    pub fn terminals_on_boot(&self, boot_id: &BootId) -> Result<Vec<TerminalRecord>> {
        let mut stmt = self.connection.prepare_cached(&format!(
            "SELECT {TERMINAL_COLUMNS} FROM terminals
             WHERE closed = 0 AND last_boot_id = ?1
             ORDER BY updated_at ASC, id ASC"
        ))?;
        let rows = stmt.query_map([boot_id.as_str()], RawTerminalRow::from_row)?;
        collect_terminals(rows)
    }

    /// Non-closed terminals from a previous boot (or missing `last_boot_id`),
    /// candidates for eager shell revival after an OS reboot.
    pub fn terminals_from_other_boot(&self, current_boot: &BootId) -> Result<Vec<TerminalRecord>> {
        let mut stmt = self.connection.prepare_cached(&format!(
            "SELECT {TERMINAL_COLUMNS} FROM terminals
             WHERE closed = 0 AND (last_boot_id IS NULL OR last_boot_id != ?1)
             ORDER BY updated_at ASC, id ASC"
        ))?;
        let rows = stmt.query_map([current_boot.as_str()], RawTerminalRow::from_row)?;
        collect_terminals(rows)
    }

    // -------------------------------------------------------------------------
    // Chats & Boot Auto-Resume Loop Breaker
    // -------------------------------------------------------------------------

    pub fn upsert_chat(&self, record: &ChatRecord) -> Result<()> {
        let queued_prompts_json = serde_json::to_string(&record.queued_prompts)?;
        let mut stmt = self.connection.prepare_cached(
            "INSERT INTO chats (
                thread_id, endpoint_id, workspace_id, cwd, agent, adapter, session_id, title,
                run_state, blocked_reason, last_tool, auto_continue, auto_resume_turn_id,
                auto_resume_count, queued_prompts_json, last_boot_id, worker_pid, archived,
                updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19
            )
            ON CONFLICT(thread_id) DO UPDATE SET
                endpoint_id = excluded.endpoint_id,
                workspace_id = excluded.workspace_id,
                cwd = excluded.cwd,
                agent = excluded.agent,
                adapter = excluded.adapter,
                session_id = excluded.session_id,
                title = excluded.title,
                run_state = excluded.run_state,
                blocked_reason = excluded.blocked_reason,
                last_tool = excluded.last_tool,
                auto_continue = excluded.auto_continue,
                auto_resume_turn_id = excluded.auto_resume_turn_id,
                auto_resume_count = excluded.auto_resume_count,
                queued_prompts_json = excluded.queued_prompts_json,
                last_boot_id = excluded.last_boot_id,
                worker_pid = excluded.worker_pid,
                archived = excluded.archived,
                updated_at = excluded.updated_at",
        )?;
        stmt.execute(params![
            record.thread_id.to_string(),
            record.endpoint_id.as_str(),
            record.workspace_id,
            record.cwd,
            record.agent.name(),
            i64::from(record.adapter),
            record.session_id,
            record.title,
            record.run_state.as_str(),
            record.blocked_reason,
            record.last_tool,
            i64::from(record.auto_continue),
            record.auto_resume_turn_id,
            i64::from(record.auto_resume_count),
            queued_prompts_json,
            record.last_boot_id.as_ref().map(BootId::as_str),
            record.worker_pid.map(i64::from),
            i64::from(record.archived),
            record.updated_at,
        ])?;
        Ok(())
    }

    pub fn get_chat(&self, thread_id: &ThreadId) -> Result<Option<ChatRecord>> {
        let mut stmt = self.connection.prepare_cached(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats WHERE thread_id = ?1"
        ))?;
        let raw = stmt
            .query_row([thread_id.to_string()], RawChatRow::from_row)
            .optional()?;
        raw.map(RawChatRow::into_record).transpose()
    }

    pub fn list_chats(&self, include_archived: bool) -> Result<Vec<ChatRecord>> {
        let sql = if include_archived {
            format!("SELECT {CHAT_COLUMNS} FROM chats ORDER BY updated_at ASC, thread_id ASC")
        } else {
            format!(
                "SELECT {CHAT_COLUMNS} FROM chats WHERE archived = 0 \
                 ORDER BY updated_at ASC, thread_id ASC"
            )
        };
        let mut stmt = self.connection.prepare_cached(&sql)?;
        let rows = stmt.query_map([], RawChatRow::from_row)?;
        collect_chats(rows)
    }

    pub fn set_chat_archived(
        &self,
        thread_id: &ThreadId,
        archived: bool,
        updated_at: i64,
    ) -> Result<bool> {
        let mut stmt = self.connection.prepare_cached(
            "UPDATE chats SET archived = ?2, updated_at = ?3 WHERE thread_id = ?1",
        )?;
        Ok(stmt.execute(params![
            thread_id.to_string(),
            i64::from(archived),
            updated_at
        ])? > 0)
    }

    pub fn set_chat_auto_continue(
        &self,
        thread_id: &ThreadId,
        enabled: bool,
        updated_at: i64,
    ) -> Result<bool> {
        let mut stmt = self.connection.prepare_cached(
            "UPDATE chats SET auto_continue = ?2, updated_at = ?3 WHERE thread_id = ?1",
        )?;
        Ok(stmt.execute(params![
            thread_id.to_string(),
            i64::from(enabled),
            updated_at
        ])? > 0)
    }

    pub fn delete_chat(&self, thread_id: &ThreadId) -> Result<bool> {
        let mut stmt = self
            .connection
            .prepare_cached("DELETE FROM chats WHERE thread_id = ?1")?;
        Ok(stmt.execute([thread_id.to_string()])? > 0)
    }

    /// Non-archived chats whose `last_boot_id` matches `boot_id` (same boot:
    /// probe and reattach live detached chat workers).
    pub fn chats_on_boot(&self, boot_id: &BootId) -> Result<Vec<ChatRecord>> {
        let mut stmt = self.connection.prepare_cached(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats
             WHERE archived = 0 AND last_boot_id = ?1
             ORDER BY updated_at ASC, thread_id ASC"
        ))?;
        let rows = stmt.query_map([boot_id.as_str()], RawChatRow::from_row)?;
        collect_chats(rows)
    }

    /// Non-archived chats from a previous boot (or missing `last_boot_id`).
    pub fn chats_from_other_boot(&self, current_boot: &BootId) -> Result<Vec<ChatRecord>> {
        let mut stmt = self.connection.prepare_cached(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats
             WHERE archived = 0 AND (last_boot_id IS NULL OR last_boot_id != ?1)
             ORDER BY updated_at ASC, thread_id ASC"
        ))?;
        let rows = stmt.query_map([current_boot.as_str()], RawChatRow::from_row)?;
        collect_chats(rows)
    }

    /// Non-archived chats from a previous boot eligible for automatic reboot
    /// continuation: `auto_continue = true`, never `blocked`, either `working`
    /// or holding queued prompts, and below [`MAX_AUTO_RESUME_PER_TURN`].
    pub fn chats_eligible_for_auto_continue(
        &self,
        current_boot: &BootId,
    ) -> Result<Vec<ChatRecord>> {
        let candidates = self.chats_from_other_boot(current_boot)?;
        Ok(candidates
            .into_iter()
            .filter(|chat| {
                chat.auto_continue
                    && chat.run_state != RunState::Blocked
                    && (chat.run_state == RunState::Working || !chat.queued_prompts.is_empty())
                    && chat.auto_resume_count < MAX_AUTO_RESUME_PER_TURN
            })
            .collect())
    }

    /// Atomically enforces the 1-per-turn auto-resume loop breaker.
    ///
    /// Returns `Ok(true)` and records the claim (transitioning `run_state` to
    /// [`RunState::Resuming`] and incrementing `auto_resume_count`) if and only
    /// if the chat exists, is not archived, has `auto_continue` enabled, is not
    /// [`RunState::Blocked`], and has not already reached
    /// [`MAX_AUTO_RESUME_PER_TURN`] for `turn_id`.
    pub fn try_claim_auto_resume(
        &mut self,
        thread_id: &ThreadId,
        turn_id: &str,
        updated_at: i64,
    ) -> Result<bool> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = thread_id.to_string();
        let row: Option<(i64, i64, String, Option<String>, i64)> = tx
            .query_row(
                "SELECT archived, auto_continue, run_state, auto_resume_turn_id, auto_resume_count
                 FROM chats WHERE thread_id = ?1",
                [&id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((archived, auto_continue, run_state_raw, prev_turn, prev_count)) = row else {
            return Ok(false);
        };
        let run_state: RunState = run_state_raw.parse()?;
        if archived != 0 || auto_continue == 0 || run_state == RunState::Blocked {
            return Ok(false);
        }
        let same_turn = prev_turn.as_deref() == Some(turn_id);
        let current_count = u32::try_from(prev_count).unwrap_or(u32::MAX);
        if same_turn && current_count >= MAX_AUTO_RESUME_PER_TURN {
            return Ok(false);
        }
        let next_count = if same_turn {
            current_count.saturating_add(1)
        } else {
            1
        };
        tx.execute(
            "UPDATE chats
             SET auto_resume_turn_id = ?2,
                 auto_resume_count = ?3,
                 run_state = ?4,
                 updated_at = ?5
             WHERE thread_id = ?1",
            params![
                id,
                turn_id,
                i64::from(next_count),
                RunState::Resuming.as_str(),
                updated_at,
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Resets the loop-breaker counter when the user submits a new prompt.
    pub fn reset_auto_resume_for_new_turn(
        &self,
        thread_id: &ThreadId,
        turn_id: Option<&str>,
        updated_at: i64,
    ) -> Result<bool> {
        let mut stmt = self.connection.prepare_cached(
            "UPDATE chats
             SET auto_resume_turn_id = ?2, auto_resume_count = 0, updated_at = ?3
             WHERE thread_id = ?1",
        )?;
        Ok(stmt.execute(params![thread_id.to_string(), turn_id, updated_at])? > 0)
    }

    // -------------------------------------------------------------------------
    // Bounded Idempotency Receipts
    // -------------------------------------------------------------------------

    /// Looks up a previously recorded reply for `command_id`.
    pub fn get_receipt(&self, command_id: &CommandId) -> Result<Option<Reply>> {
        let mut stmt = self
            .connection
            .prepare_cached("SELECT reply_json FROM command_receipts WHERE command_id = ?1")?;
        let raw: Option<String> = stmt
            .query_row([command_id.0.to_string()], |row| row.get(0))
            .optional()?;
        raw.as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(Error::from)
    }

    /// Records `reply` for `reply.id` and enforces the bounded retention limit
    /// ([`MAX_COMMAND_RECEIPTS`]). Re-recording an existing `command_id` is a
    /// no-op so the first reply remains authoritative.
    pub fn record_receipt(&mut self, reply: &Reply, created_at: i64) -> Result<()> {
        let reply_json = serde_json::to_string(reply)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO command_receipts (command_id, seq, reply_json, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                reply.id.0.to_string(),
                i64::try_from(reply.seq).unwrap_or(i64::MAX),
                reply_json,
                created_at,
            ],
        )?;
        tx.execute(
            "DELETE FROM command_receipts
             WHERE rowid NOT IN (
                 SELECT rowid FROM command_receipts ORDER BY rowid DESC LIMIT ?1
             )",
            [MAX_COMMAND_RECEIPTS as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Returns the number of currently stored command receipts.
    pub fn receipt_count(&self) -> Result<usize> {
        let count: i64 =
            self.connection
                .query_row("SELECT count(*) FROM command_receipts", [], |row| {
                    row.get(0)
                })?;
        Ok(usize::try_from(count).unwrap_or(0))
    }
}

fn collect_terminals(
    rows: rusqlite::MappedRows<
        '_,
        impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<RawTerminalRow>,
    >,
) -> Result<Vec<TerminalRecord>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row?.into_record()?);
    }
    Ok(out)
}

fn collect_chats(
    rows: rusqlite::MappedRows<'_, impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<RawChatRow>>,
) -> Result<Vec<ChatRecord>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row?.into_record()?);
    }
    Ok(out)
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

fn enable_wal(connection: &Connection) -> rusqlite::Result<()> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match connection.pragma_query_value::<String, _>(None, "journal_mode", |row| row.get(0)) {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => return Ok(()),
            Ok(_) => {}
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) => return Err(error),
        }
        match connection.pragma_update(None, "journal_mode", "WAL") {
            Ok(()) => return Ok(()),
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

fn query_user_version(connection: &Connection) -> rusqlite::Result<i64> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match connection.pragma_query_value(None, "user_version", |row| row.get(0)) {
            Ok(version) => return Ok(version),
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
