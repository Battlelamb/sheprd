//! Short-lived, local coordination between chats of one Git repository.
//! Kept apart from searchable memory. Never store diffs, prompts or commands.
mod groups;
pub mod network;
use crate::{Result, safety};
pub use groups::Group;
use network::Network;
use rusqlite::{Connection, params};
use serde::Serialize;
use std::{path::Path, time::Duration};
use uuid::Uuid;

pub const LIFETIME: i64 = 15 * 60;
const MAX_EVENTS: i64 = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Member {
    pub chat: String,
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub branch: String,
    #[serde(skip)]
    pub worktree: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Active,
    Plan,
    Edit,
    Commit(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Activity {
    pub member: Member,
    pub path: String,
    pub symbol: Option<String>,
    #[serde(skip)]
    symbol_id: Option<Uuid>,
    pub action: Action,
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    Worktree,
    File,
    Symbol,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Peer {
    pub reason: Match,
    pub activity: Activity,
}

impl Activity {
    fn matches(&self, other: &Self) -> Option<Match> {
        if !self.path.is_empty() && self.path == other.path {
            match (&self.symbol, &other.symbol) {
                (Some(a), Some(b)) if a == b => return Some(Match::Symbol),
                (Some(_), Some(_)) => {}
                _ => return Some(Match::File),
            }
        }
        (self.member.worktree == other.member.worktree).then_some(Match::Worktree)
    }
}

/// One strongest, most recent observation per other chat. Never expand
/// transitively: a match on A–B and B–C does not share C's work with A.
pub fn peers(events: &[Activity], me: &Member) -> Vec<Peer> {
    let ours: Vec<_> = events.iter().filter(|e| &e.member == me).collect();
    if ours.is_empty() {
        return Vec::new();
    }
    let mut found = std::collections::BTreeMap::new();
    for e in events.iter().filter(|e| e.member.chat != me.chat) {
        let reason = ours.iter().filter_map(|own| own.matches(e)).max();
        if let Some(reason) = reason {
            let key = (reason, e.action != Action::Active, e.at);
            if found
                .get(&e.member.chat)
                .is_none_or(|(best, _)| *best < key)
            {
                found.insert(&e.member.chat, (key, e));
            }
        }
    }
    let mut found: Vec<_> = found.into_values().collect();
    found.sort_by_key(|(key, _)| std::cmp::Reverse(*key));
    found
        .into_iter()
        .take(8)
        .map(|((reason, _, _), e)| Peer {
            reason,
            activity: e.clone(),
        })
        .collect()
}

pub struct Ledger {
    db: Connection,
    network: Option<(Uuid, Network)>,
    repository: Uuid,
}

impl Ledger {
    pub fn open(path: &Path) -> Result<Self> {
        sheprd_client::private_file::prepare(path)?;
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_millis(15))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS activity (
            chat TEXT NOT NULL, agent TEXT NOT NULL, branch TEXT NOT NULL, worktree TEXT NOT NULL,
            path TEXT NOT NULL, symbol TEXT NOT NULL, kind INTEGER NOT NULL,
            sha TEXT, at INTEGER NOT NULL, UNIQUE(chat,path,symbol,kind)
        )",
        )?;
        Ok(Self {
            db,
            repository: Uuid::new_v5(&Uuid::NAMESPACE_URL, path.as_os_str().as_encoded_bytes()),
            network: None,
        })
    }

    pub fn connect(&mut self, project: Uuid, network: Network) {
        self.network = Some((project, network));
    }

    /// Recheck leases even if the desktop stopped without a disconnect.
    pub fn refresh_after(&self) -> i64 {
        if self.network.is_some() {
            network::LEASE / 4
        } else {
            LIFETIME
        }
    }

    /// SQLite changes this per connection when another writer commits.
    /// Skip re-reading the whole ledger in quiet chats.
    pub fn revision(&self) -> Result<(i64, u64, Option<i64>)> {
        let version = self
            .db
            .pragma_query_value(None, "data_version", |row| row.get(0))?;
        let incoming = self
            .network
            .as_ref()
            .and_then(|(_, net)| net.version().ok());
        Ok((version, self.db.total_changes(), incoming))
    }

    pub fn leave(&self, chat: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM activity WHERE chat=?", [chat])?;
        if let Some((_, net)) = &self.network {
            net.withdraw(chat)?;
        }
        Ok(())
    }

    /// Replace plans with edits, and edits with the observed commit only
    /// for the submitting chat. A commit never clears someone else's edit.
    pub fn record(
        &mut self,
        member: &Member,
        action: &Action,
        targets: &[(String, Option<String>)],
        now: i64,
    ) -> Result<()> {
        let (kind, sha) = match action {
            Action::Active => (0, None),
            Action::Plan => (1, None),
            Action::Edit => (2, None),
            Action::Commit(id) => (3, Some(id.as_str())),
        };
        for value in [
            &member.chat,
            &member.agent,
            &member.branch,
            &member.worktree,
        ] {
            validate(value)?;
        }
        if let Some(id) = sha {
            validate(id)?;
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM activity WHERE at < ?1 OR at > ?2 OR
            (chat=?3 AND (worktree<>?4 OR branch<>?5 OR agent<>?6))",
            params![
                now - LIFETIME,
                now,
                member.chat,
                member.worktree,
                member.branch,
                member.agent
            ],
        )?;
        for (path, symbol) in targets.iter().take(32) {
            validate(path)?;
            let symbol = symbol.as_deref().unwrap_or_default();
            validate(symbol)?;
            if kind >= 2 {
                tx.execute(
                    "DELETE FROM activity WHERE chat=?1 AND path=?2 AND kind IN (1,2)
                    AND (symbol=?3 OR symbol='' OR ?4=3)",
                    params![member.chat, path, symbol, kind],
                )?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO activity
                (chat,agent,branch,worktree,path,symbol,kind,sha,at)
                VALUES (?,?,?,?,?,?,?,?,?)",
                params![
                    member.chat,
                    member.agent,
                    member.branch,
                    member.worktree,
                    path,
                    symbol,
                    kind,
                    sha,
                    now
                ],
            )?;
        }
        tx.execute(
            "DELETE FROM activity WHERE rowid IN
             (SELECT rowid FROM activity ORDER BY at DESC, rowid DESC LIMIT -1 OFFSET ?)",
            [MAX_EVENTS],
        )?;
        tx.commit()?;
        // Local activity must keep working when the host-wide cache is busy.
        if self.network.is_some()
            && !matches!(action, Action::Active)
            && let Ok(events) = self.local(now)
            && let Some((project, net)) = &mut self.network
        {
            let _ = net.publish(*project, &member.chat, &events, now);
        }
        Ok(())
    }

    pub fn recent(&self, now: i64) -> Result<Vec<Activity>> {
        let mut events = self.local(now)?;
        if let Some((project, net)) = &self.network {
            let _ = net.append(*project, &mut events, now);
            events.sort_by_key(|e| std::cmp::Reverse(e.at));
        }
        Ok(events)
    }

    fn local(&self, now: i64) -> Result<Vec<Activity>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT chat,agent,branch,worktree,path,symbol,kind,sha,at FROM activity
            WHERE at BETWEEN ?1 AND ?2 ORDER BY at DESC,rowid DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![now - LIFETIME, now, MAX_EVENTS], |row| {
            let symbol: String = row.get(5)?;
            Ok(Activity {
                member: Member {
                    host: None,
                    chat: row.get(0)?,
                    agent: row.get(1)?,
                    branch: row.get(2)?,
                    worktree: row.get(3)?,
                },
                path: row.get(4)?,
                symbol_id: None,
                symbol: (!symbol.is_empty()).then_some(symbol),
                action: match row.get::<_, i64>(6)? {
                    1 => Action::Plan,
                    2 => Action::Edit,
                    3 => Action::Commit(row.get(7)?),
                    _ => Action::Active,
                },
                at: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn validate(value: &str) -> Result<()> {
    if value.len() > 256 {
        return Err(crate::Error::TooLong {
            what: "pod label",
            max: 256,
        });
    }
    if value.chars().any(char::is_control) {
        return Err(crate::Unsafe::Invisible.into());
    }
    safety::check(value)?;
    Ok(())
}
