//! Bounded in-memory audit log of broker operations.
//!
//! Records every lease transition, lifecycle action, and guest-agent dispatch
//! without ever recording secrets, typed text, or command output.

use crate::history::Sink;
use sheprd_machine_broker_client::protocol::{AuditEntry, MAX_AUDIT_LIMIT, Owner};
use std::{
    collections::VecDeque,
    time::{SystemTime, UNIX_EPOCH},
};

/// Maximum entries kept in memory before oldest records roll off.
pub const MAX_AUDIT_ENTRIES: usize = 1024;

#[derive(Debug, Default)]
pub struct AuditLog {
    next_seq: u64,
    entries: VecDeque<AuditEntry>,
    /// Passes each entry on to the history on disk, when one is kept.
    history: Option<Sink>,
}

impl AuditLog {
    pub(crate) fn pass_on(&mut self, history: Sink) {
        self.history = Some(history);
    }

    pub fn record(
        &mut self,
        action: impl Into<String>,
        machine: Option<String>,
        owner: Option<Owner>,
        outcome: impl Into<String>,
    ) {
        self.next_seq = self.next_seq.saturating_add(1);
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        if self.entries.len() >= MAX_AUDIT_ENTRIES {
            self.entries.pop_front();
        }
        let entry = AuditEntry {
            seq: self.next_seq,
            timestamp_ms,
            action: action.into(),
            machine,
            owner,
            outcome: outcome.into(),
        };
        if let Some(history) = &self.history {
            history.send(&entry);
        }
        self.entries.push_back(entry);
    }

    /// Returns entries with `seq > since` (or all entries if `since` is `None`),
    /// capped at `limit` (defaulting to and never exceeding [`MAX_AUDIT_LIMIT`]).
    pub fn list(&self, since: Option<u64>, limit: Option<u32>) -> Vec<AuditEntry> {
        let cap = limit.unwrap_or(MAX_AUDIT_LIMIT).min(MAX_AUDIT_LIMIT) as usize;
        let min_seq = since.unwrap_or(0);
        let filtered: Vec<AuditEntry> = self
            .entries
            .iter()
            .filter(|entry| entry.seq > min_seq)
            .cloned()
            .collect();
        if filtered.len() > cap {
            filtered[filtered.len() - cap..].to_vec()
        } else {
            filtered
        }
    }
}

#[cfg(test)]
mod tests;
