//! Durable delivery queue and recoverable claim coordination for `pending_deliveries`.
//!
//! Multiple senders (background scheduler, owner API, desktop UI) can race to
//! deliver an owner's answer. Claiming a delivery inside an `IMMEDIATE` SQLite
//! transaction ensures at most one sender dispatches a given delivery at a time,
//! while a bounded claim TTL (`DELIVERY_CLAIM_TTL_SECS`) guarantees crash recovery.

use super::{
    Store,
    rows::{row_to_delivery, row_to_suggestion},
};
use crate::{Error, PendingDelivery, Result, Suggestion, SuggestionState};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::str::FromStr;
use uuid::Uuid;

/// How long an in-flight delivery claim suppresses duplicate dispatch before
/// becoming recoverable after a crash (exceeds the 300s headless prompt timeout).
pub const DELIVERY_CLAIM_TTL_SECS: i64 = 600;

impl Store {
    /// Queue a durable prompt for delivery to the bot's chat thread.
    pub fn enqueue_delivery(
        &mut self,
        item_number: Option<i64>,
        kind: &str,
        prompt: &str,
        now: i64,
    ) -> Result<i64> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidInput(
                "delivery prompt cannot be empty".to_owned(),
            ));
        }
        self.conn.execute(
            "INSERT INTO pending_deliveries (item_number, kind, prompt, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![item_number, kind, trimmed, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// List undelivered prompts oldest first, bounded by `limit`.
    pub fn list_pending_deliveries(&self, limit: usize) -> Result<Vec<PendingDelivery>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, item_number, kind, prompt, created_at, delivered_at
             FROM pending_deliveries
             WHERE delivered_at IS NULL
             ORDER BY id ASC
             LIMIT ?1",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![limit.clamp(1, 100) as i64], row_to_delivery)? {
            out.push(row?);
        }
        Ok(out)
    }

    /// Atomically claim the oldest deliverable pending prompt whose claim is
    /// either absent or expired (`claimed_at <= now - DELIVERY_CLAIM_TTL_SECS`).
    pub fn claim_next_pending_delivery(&mut self, now: i64) -> Result<Option<PendingDelivery>> {
        let stale_before = now.saturating_sub(DELIVERY_CLAIM_TTL_SECS);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let candidate = tx
            .query_row(
                "SELECT id, item_number, kind, prompt, created_at, delivered_at
                 FROM pending_deliveries
                 WHERE delivered_at IS NULL
                   AND (claimed_at IS NULL OR claimed_at <= ?1)
                 ORDER BY id ASC
                 LIMIT 1",
                params![stale_before],
                row_to_delivery,
            )
            .optional()?;
        if let Some(ref delivery) = candidate {
            tx.execute(
                "UPDATE pending_deliveries SET claimed_at = ?1 WHERE id = ?2",
                params![now, delivery.id],
            )?;
        }
        tx.commit()?;
        Ok(candidate)
    }

    /// Atomically claim the newest deliverable pending prompt for `item_number`.
    pub fn claim_latest_pending_delivery_for_item(
        &mut self,
        item_number: i64,
        now: i64,
    ) -> Result<Option<PendingDelivery>> {
        let stale_before = now.saturating_sub(DELIVERY_CLAIM_TTL_SECS);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let candidate = tx
            .query_row(
                "SELECT id, item_number, kind, prompt, created_at, delivered_at
                 FROM pending_deliveries
                 WHERE delivered_at IS NULL
                   AND item_number = ?1
                   AND (claimed_at IS NULL OR claimed_at <= ?2)
                 ORDER BY id DESC
                 LIMIT 1",
                params![item_number, stale_before],
                row_to_delivery,
            )
            .optional()?;
        if let Some(ref delivery) = candidate {
            tx.execute(
                "UPDATE pending_deliveries SET claimed_at = ?1 WHERE id = ?2",
                params![now, delivery.id],
            )?;
        }
        tx.commit()?;
        Ok(candidate)
    }

    /// Atomically claim one specific deliverable pending prompt by `id`.
    pub fn claim_pending_delivery(&mut self, id: i64, now: i64) -> Result<Option<PendingDelivery>> {
        let stale_before = now.saturating_sub(DELIVERY_CLAIM_TTL_SECS);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let candidate = tx
            .query_row(
                "SELECT id, item_number, kind, prompt, created_at, delivered_at
                 FROM pending_deliveries
                 WHERE id = ?1
                   AND delivered_at IS NULL
                   AND (claimed_at IS NULL OR claimed_at <= ?2)",
                params![id, stale_before],
                row_to_delivery,
            )
            .optional()?;
        if let Some(ref delivery) = candidate {
            tx.execute(
                "UPDATE pending_deliveries SET claimed_at = ?1 WHERE id = ?2",
                params![now, delivery.id],
            )?;
        }
        tx.commit()?;
        Ok(candidate)
    }

    /// Release a claim after a failed delivery attempt so another sender can retry.
    pub fn release_delivery_claim(&mut self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE pending_deliveries SET claimed_at = NULL WHERE id = ?1 AND delivered_at IS NULL",
            params![id],
        )?;
        Ok(())
    }

    /// Mark a pending delivery as sent and clear any active claim.
    pub fn mark_delivery_sent(&mut self, id: i64, sent_at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE pending_deliveries SET delivered_at = ?1, claimed_at = NULL WHERE id = ?2 AND delivered_at IS NULL",
            params![sent_at, id],
        )?;
        Ok(())
    }

    /// Atomically update a suggestion's state and, only on the transition into
    /// `Accepted`, enqueue one fenced `pending_deliveries` row inside the same
    /// `IMMEDIATE` SQLite transaction so concurrent acceptance requests can
    /// never start the same work twice.
    pub fn set_suggestion_state_and_enqueue(
        &mut self,
        id: Uuid,
        state: SuggestionState,
        now: i64,
    ) -> Result<(Suggestion, Option<i64>)> {
        let id_str = id.to_string();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (title, ask, prev_raw): (String, String, String) = tx
            .query_row(
                "SELECT title, ask, state FROM suggestions WHERE id = ?1",
                params![&id_str],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("suggestion {id}")))?;
        let prev_state = SuggestionState::from_str(&prev_raw)
            .map_err(|e| Error::InvalidInput(format!("corrupt suggestion state: {e}")))?;

        tx.execute(
            "UPDATE suggestions SET state = ?1, updated_at = ?2 WHERE id = ?3",
            params![state.as_str(), now, &id_str],
        )?;

        let delivery_id =
            if state == SuggestionState::Accepted && prev_state != SuggestionState::Accepted {
                let prompt = crate::look_around::format_accepted_suggestion_prompt(&title, &ask);
                tx.execute(
                    "INSERT INTO pending_deliveries (item_number, kind, prompt, created_at)
                     VALUES (NULL, 'suggestion', ?1, ?2)",
                    params![prompt, now],
                )?;
                Some(tx.last_insert_rowid())
            } else {
                None
            };

        let updated = tx.query_row(
            "SELECT id, title, why, ask, link, state, created_at, updated_at
             FROM suggestions WHERE id = ?1",
            params![&id_str],
            row_to_suggestion,
        )?;
        tx.commit()?;
        Ok((updated, delivery_id))
    }
}
