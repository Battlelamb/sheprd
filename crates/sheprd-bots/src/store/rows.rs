//! SQLite row mappers for `Store`.

use crate::{
    BackgroundRun, BackgroundRunKind, Item, ItemQuestion, ItemStatus, Origin, PendingDelivery,
    Suggestion, SuggestionState, Trigger, TriggerSchedule, Wait, WaitKind, WaitState,
};
use rusqlite::Row;
use std::str::FromStr;
use uuid::Uuid;

pub(super) fn parse_uuid_col(raw: String, col: usize) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(&raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e))
    })
}

pub(super) fn parse_json_col<T: serde::de::DeserializeOwned>(
    raw: String,
    col: usize,
) -> rusqlite::Result<T> {
    serde_json::from_str(&raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e))
    })
}

pub(super) fn row_to_item(r: &Row<'_>) -> rusqlite::Result<Item> {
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

pub(super) fn row_to_suggestion(r: &Row<'_>) -> rusqlite::Result<Suggestion> {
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

pub(super) fn row_to_trigger(r: &Row<'_>) -> rusqlite::Result<Trigger> {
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

pub(super) fn row_to_wait(r: &Row<'_>) -> rusqlite::Result<Wait> {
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

pub(super) fn row_to_bg_run(r: &Row<'_>) -> rusqlite::Result<BackgroundRun> {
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

pub(super) fn row_to_delivery(r: &Row<'_>) -> rusqlite::Result<PendingDelivery> {
    Ok(PendingDelivery {
        id: r.get(0)?,
        item_number: r.get(1)?,
        kind: r.get(2)?,
        prompt: r.get(3)?,
        created_at: r.get(4)?,
        delivered_at: r.get(5)?,
    })
}
