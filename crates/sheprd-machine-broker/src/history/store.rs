//! The history file.

use crate::{Error, Result};
use rusqlite::{Connection, ErrorCode, Row, params};
use sheprd_machine_broker_client::protocol::{
    AuditEntry, History, Owner, OwnerContext, OwnerKind, Turn, TurnEnd,
};
use std::{fs::OpenOptions, path::Path, time::Duration};

const SCHEMA_VERSION: i64 = 1;
const SCHEMA: &str = "
CREATE TABLE turns (
    id INTEGER PRIMARY KEY,
    machine TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    owner_label TEXT NOT NULL,
    owner_kind TEXT NOT NULL,
    project TEXT,
    worktree TEXT,
    started_ms INTEGER NOT NULL,
    seen_ms INTEGER NOT NULL,
    ended_ms INTEGER,
    end_reason TEXT,
    commands INTEGER NOT NULL DEFAULT 0,
    screenshots INTEGER NOT NULL DEFAULT 0,
    inputs INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX turns_started ON turns (started_ms);
CREATE TABLE events (
    id INTEGER PRIMARY KEY,
    seq INTEGER NOT NULL,
    at_ms INTEGER NOT NULL,
    action TEXT NOT NULL,
    outcome TEXT NOT NULL,
    machine TEXT,
    owner_id TEXT,
    owner_label TEXT,
    owner_kind TEXT,
    project TEXT,
    worktree TEXT
);
CREATE INDEX events_at ON events (at_ms);
";
const KEEP_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Rows kept in each table whatever their age. Every column is bounded, so
/// this bounds the file, to some tens of megabytes.
const MAX_ROWS: i64 = 50_000;

#[derive(Default)]
pub(super) struct Counts {
    pub(super) commands: u32,
    pub(super) screenshots: u32,
    pub(super) inputs: u32,
}

pub(super) struct Store {
    db: Connection,
}

impl Store {
    /// Opens or makes the file, ends turns a crash left open, and drops old
    /// rows. A damaged file is set aside and a new one started.
    pub(super) fn open(path: &Path, now_ms: u64) -> Result<Self> {
        let store = match Self::open_file(path) {
            Err(Error::History(rusqlite::Error::SqliteFailure(error, _)))
                if matches!(
                    error.code,
                    ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase
                ) =>
            {
                tracing::warn!("Machine history is damaged; starting a new one");
                std::fs::rename(path, path.with_extension("damaged"))?;
                for suffix in ["-wal", "-shm"] {
                    let mut name = path.as_os_str().to_owned();
                    name.push(suffix);
                    let _ = std::fs::remove_file(name);
                }
                Self::open_file(path)?
            }
            other => other?,
        };
        store.db.execute(
            "UPDATE turns SET ended_ms = seen_ms, end_reason = ?1 WHERE ended_ms IS NULL",
            [name_of(&TurnEnd::Interrupted)?],
        )?;
        store.prune(now_ms)?;
        Ok(store)
    }

    fn open_file(path: &Path) -> Result<Self> {
        // On a new Mac nothing has made the state folder yet.
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        drop(options.open(path)?);
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.pragma_update(None, "temp_store", "MEMORY")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let _: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        let transaction = db.transaction()?;
        let found: i64 = transaction.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if found > SCHEMA_VERSION {
            return Err(Error::Unsupported(
                "the machine history was written by a newer version".into(),
            ));
        }
        if found < 1 {
            transaction.execute_batch(SCHEMA)?;
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        transaction.commit()?;
        Ok(Self { db })
    }

    pub(super) fn start_turn(&self, machine: &str, owner: &Owner, at: u64) -> Result<i64> {
        let context = owner.context.as_deref();
        self.db
            .prepare_cached(
                "INSERT INTO turns (machine, owner_id, owner_label, owner_kind, project,
                    worktree, started_ms, seen_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            )?
            .execute(params![
                machine,
                owner.id,
                owner.label,
                name_of(&owner.kind)?,
                context.map(|context| context.project.as_str()),
                context.and_then(|context| context.worktree.as_deref()),
                integer(at),
            ])?;
        Ok(self.db.last_insert_rowid())
    }

    pub(super) fn update_turn(&self, row: i64, counts: &Counts, seen_ms: u64) -> Result<()> {
        self.db
            .prepare_cached(
                "UPDATE turns SET commands = ?2, screenshots = ?3, inputs = ?4, seen_ms = ?5
                 WHERE id = ?1",
            )?
            .execute(params![
                row,
                counts.commands,
                counts.screenshots,
                counts.inputs,
                integer(seen_ms),
            ])?;
        Ok(())
    }

    pub(super) fn end_turn(&self, row: i64, at: u64, end: TurnEnd) -> Result<()> {
        self.db.execute(
            "UPDATE turns SET ended_ms = MAX(?2, started_ms), end_reason = ?3 WHERE id = ?1",
            params![row, integer(at), name_of(&end)?],
        )?;
        Ok(())
    }

    pub(super) fn add_event(&self, entry: &AuditEntry) -> Result<()> {
        // An agent's own words when asking for a person can name accounts or
        // codes; the app shows them live, and they are not kept.
        let outcome = if entry.action == "pause_for_human" {
            ""
        } else {
            &entry.outcome
        };
        let owner = entry.owner.as_ref();
        let context = owner.and_then(|owner| owner.context.as_deref());
        self.db
            .prepare_cached(
                "INSERT INTO events (seq, at_ms, action, outcome, machine, owner_id, owner_label,
                    owner_kind, project, worktree)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?
            .execute(params![
                integer(entry.seq),
                integer(entry.timestamp_ms),
                entry.action,
                outcome,
                entry.machine,
                owner.map(|owner| owner.id.as_str()),
                owner.map(|owner| owner.label.as_str()),
                owner.map(|owner| name_of(&owner.kind)).transpose()?,
                context.map(|context| context.project.as_str()),
                context.and_then(|context| context.worktree.as_deref()),
            ])?;
        Ok(())
    }

    /// A renamed machine takes its past along.
    pub(super) fn rename(&self, before: &str, after: &str) -> Result<()> {
        for table in ["turns", "events"] {
            self.db.execute(
                &format!("UPDATE {table} SET machine = ?2 WHERE machine = ?1"),
                params![before, after],
            )?;
        }
        Ok(())
    }

    pub(super) fn query(
        &self,
        since_ms: Option<u64>,
        until_ms: Option<u64>,
        limit: usize,
    ) -> Result<History> {
        let since = integer(since_ms.unwrap_or(0));
        let until = integer(until_ms.unwrap_or(u64::MAX));
        // One more than asked tells whether any were left out.
        let fetch = i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1);
        let mut turns = self
            .db
            .prepare_cached(
                "SELECT owner_id, owner_label, owner_kind, project, worktree, id, machine,
                    started_ms, ended_ms, end_reason, commands, screenshots, inputs
                 FROM turns WHERE started_ms < ?2 AND (ended_ms IS NULL OR ended_ms >= ?1)
                 ORDER BY started_ms DESC, id DESC LIMIT ?3",
            )?
            .query_map(params![since, until, fetch], turn)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut events = self
            .db
            .prepare_cached(
                "SELECT owner_id, owner_label, owner_kind, project, worktree, seq, at_ms, action,
                    outcome, machine
                 FROM events WHERE at_ms >= ?1 AND at_ms < ?2
                 ORDER BY at_ms DESC, id DESC LIMIT ?3",
            )?
            .query_map(params![since, until, fetch], event)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let truncated = turns.len() > limit || events.len() > limit;
        turns.truncate(limit);
        events.truncate(limit);
        Ok(History {
            turns,
            events,
            truncated,
            problem: None,
        })
    }

    pub(super) fn prune(&self, now_ms: u64) -> Result<()> {
        let oldest = integer(now_ms.saturating_sub(KEEP_MS));
        self.db.execute(
            "DELETE FROM turns WHERE ended_ms IS NOT NULL AND (ended_ms < ?1 OR id <=
                (SELECT MAX(id) FROM turns) - ?2)",
            params![oldest, MAX_ROWS],
        )?;
        self.db.execute(
            "DELETE FROM events WHERE at_ms < ?1 OR id <= (SELECT MAX(id) FROM events) - ?2",
            params![oldest, MAX_ROWS],
        )?;
        Ok(())
    }
}

fn owner(row: &Row<'_>) -> rusqlite::Result<Option<Owner>> {
    let (Some(id), Some(label), Some(kind)) = (
        row.get::<_, Option<String>>(0)?,
        row.get::<_, Option<String>>(1)?,
        row.get::<_, Option<String>>(2)?,
    ) else {
        return Ok(None);
    };
    let context = row
        .get::<_, Option<String>>(3)?
        .map(|project| {
            Ok::<_, rusqlite::Error>(Box::new(OwnerContext {
                project,
                worktree: row.get(4)?,
            }))
        })
        .transpose()?;
    Ok(Some(Owner {
        id,
        label,
        kind: value_of(&kind).unwrap_or(OwnerKind::Automation),
        context,
    }))
}

fn turn(row: &Row<'_>) -> rusqlite::Result<Turn> {
    let end: Option<String> = row.get(9)?;
    Ok(Turn {
        id: row.get(5)?,
        machine: row.get(6)?,
        owner: owner(row)?.ok_or(rusqlite::Error::InvalidQuery)?,
        started_ms: unsigned(row.get(7)?),
        ended_ms: row.get::<_, Option<i64>>(8)?.map(unsigned),
        end: end.map(|end| value_of(&end).unwrap_or(TurnEnd::Unknown)),
        commands: row.get(10)?,
        screenshots: row.get(11)?,
        inputs: row.get(12)?,
    })
}

fn event(row: &Row<'_>) -> rusqlite::Result<AuditEntry> {
    Ok(AuditEntry {
        owner: owner(row)?,
        seq: unsigned(row.get(5)?),
        timestamp_ms: unsigned(row.get(6)?),
        action: row.get(7)?,
        outcome: row.get(8)?,
        machine: row.get(9)?,
    })
}

/// The name a protocol enum has on the wire, which is also its name on disk.
fn name_of<T: serde::Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => Ok(name),
        _ => Err(Error::Internal("unnamed history value".into())),
    }
}

fn value_of<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
}

/// SQLite integers are signed; times past the end of the range stay there.
fn integer(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}
