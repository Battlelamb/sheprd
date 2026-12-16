//! Typed argument extraction and validation for `bot-mcp` tool calls.

use std::str::FromStr;

use serde_json::{Map, Value};
use sheprd_bots::{ItemStatus, Origin, TriggerSchedule};
use sheprd_mcp::ToolResult;
use uuid::Uuid;

pub(super) const MAX_SHORT_TEXT_BYTES: usize = 1024;
pub(super) const MAX_LONG_TEXT_BYTES: usize = 32 * 1024;
pub(super) const MAX_LINK_TARGET_BYTES: usize = 2048;

pub(super) fn required_text(
    args: &Map<String, Value>,
    field: &str,
    max_bytes: usize,
) -> Result<String, ToolResult> {
    let Some(raw) = args.get(field).and_then(Value::as_str) else {
        return Err(ToolResult::error(format!(
            "Give `{field}` as a non-empty string."
        )));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ToolResult::error(format!("`{field}` cannot be empty.")));
    }
    if trimmed.len() > max_bytes {
        return Err(ToolResult::error(format!(
            "`{field}` exceeds the {max_bytes}-byte limit."
        )));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn optional_text(
    args: &Map<String, Value>,
    field: &str,
    max_bytes: usize,
) -> Result<Option<String>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if s.len() > max_bytes {
                return Err(ToolResult::error(format!(
                    "`{field}` exceeds the {max_bytes}-byte limit."
                )));
            }
            Ok(Some(s.clone()))
        }
        Some(_) => Err(ToolResult::error(format!("`{field}` must be a string."))),
    }
}

pub(super) fn optional_string_list(
    args: &Map<String, Value>,
    field: &str,
    max_items: usize,
) -> Result<Option<Vec<String>>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            if items.len() > max_items {
                return Err(ToolResult::error(format!(
                    "`{field}` allows at most {max_items} entries."
                )));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(ToolResult::error(format!(
                        "Every entry in `{field}` must be a string."
                    )));
                };
                let trimmed = s.trim();
                if trimmed.is_empty() || trimmed.len() > MAX_SHORT_TEXT_BYTES {
                    return Err(ToolResult::error(format!(
                        "Every entry in `{field}` must be a non-empty string."
                    )));
                }
                out.push(trimmed.to_owned());
            }
            Ok(Some(out))
        }
        Some(_) => Err(ToolResult::error(format!(
            "`{field}` must be an array of strings."
        ))),
    }
}

pub(super) fn required_bool(args: &Map<String, Value>, field: &str) -> Result<bool, ToolResult> {
    args.get(field)
        .and_then(Value::as_bool)
        .ok_or_else(|| ToolResult::error(format!("Give `{field}` as a boolean.")))
}

pub(super) fn optional_bool(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<bool>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(ToolResult::error(format!("`{field}` must be a boolean."))),
    }
}

pub(super) fn required_positive_i64(
    args: &Map<String, Value>,
    field: &str,
) -> Result<i64, ToolResult> {
    match args.get(field).and_then(Value::as_i64) {
        Some(n) if n >= 1 => Ok(n),
        _ => Err(ToolResult::error(format!(
            "Give `{field}` as a positive integer."
        ))),
    }
}

pub(super) fn optional_positive_i64(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<i64>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_i64() {
            Some(n) if n >= 1 => Ok(Some(n)),
            _ => Err(ToolResult::error(format!(
                "`{field}` must be a positive integer."
            ))),
        },
    }
}

pub(super) fn required_positive_u64(
    args: &Map<String, Value>,
    field: &str,
) -> Result<u64, ToolResult> {
    match args.get(field).and_then(Value::as_u64) {
        Some(n) if n >= 1 => Ok(n),
        _ => Err(ToolResult::error(format!(
            "Give `{field}` as a positive integer."
        ))),
    }
}

pub(super) fn optional_positive_usize(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<usize>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if n >= 1 => Ok(Some(n)),
            _ => Err(ToolResult::error(format!(
                "`{field}` must be a positive integer."
            ))),
        },
    }
}

pub(super) fn optional_usize(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<usize>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) => Ok(Some(n)),
            None => Err(ToolResult::error(format!(
                "`{field}` must be a non-negative integer."
            ))),
        },
    }
}

pub(super) fn required_uuid(args: &Map<String, Value>, field: &str) -> Result<Uuid, ToolResult> {
    let Some(raw) = args.get(field).and_then(Value::as_str) else {
        return Err(ToolResult::error(format!(
            "Give `{field}` as a UUID string."
        )));
    };
    Uuid::parse_str(raw.trim())
        .map_err(|_| ToolResult::error(format!("`{field}` is not a valid UUID.")))
}

pub(super) fn optional_uuid(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<Uuid>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => Uuid::parse_str(raw.trim())
            .map(Some)
            .map_err(|_| ToolResult::error(format!("`{field}` is not a valid UUID."))),
        Some(_) => Err(ToolResult::error(format!(
            "`{field}` must be a UUID string."
        ))),
    }
}

pub(super) fn optional_status(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<ItemStatus>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => ItemStatus::from_str(raw.trim())
            .map(Some)
            .map_err(|error| ToolResult::error(error.to_string())),
        Some(_) => Err(ToolResult::error(format!(
            "`{field}` must be a status string (`planned`, `working`, `waiting`, `needs_you`, `done`, `canceled`)."
        ))),
    }
}

pub(super) fn optional_origin(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<Origin>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => match raw.trim() {
            "desktop" => Ok(Some(Origin::Desktop)),
            "mobile" => Ok(Some(Origin::Mobile)),
            other => Err(ToolResult::error(format!(
                "Invalid `{field}` `{other}`: expected `desktop`, `mobile`, or an origin object."
            ))),
        },
        Some(value) => serde_json::from_value::<Origin>(value.clone())
            .map(Some)
            .map_err(|error| ToolResult::error(format!("Invalid `{field}`: {error}"))),
    }
}

pub(super) fn required_repo(args: &Map<String, Value>, field: &str) -> Result<String, ToolResult> {
    let raw = required_text(args, field, 200)?;
    let mut parts = raw.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(ToolResult::error(format!(
            "`{field}` must have the form `owner/repo`."
        )));
    };
    if owner.is_empty()
        || name.is_empty()
        || raw.chars().any(char::is_whitespace)
        || owner.contains("..")
        || name.contains("..")
    {
        return Err(ToolResult::error(format!(
            "`{field}` must have the form `owner/repo`."
        )));
    }
    Ok(raw)
}

fn parse_timestamp_value(value: &Value, field: &str) -> Result<i64, ToolResult> {
    if let Some(ts) = value.as_i64() {
        if ts > 0 {
            return Ok(ts);
        }
        return Err(ToolResult::error(format!(
            "`{field}` must be a positive Unix epoch timestamp or RFC 3339 string."
        )));
    }
    if let Some(raw) = value.as_str() {
        let trimmed = raw.trim();
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            let ts = dt.timestamp();
            if ts > 0 {
                return Ok(ts);
            }
        }
    }
    Err(ToolResult::error(format!(
        "`{field}` must be a positive Unix epoch timestamp or RFC 3339 string (e.g. `2026-12-15T18:00:00Z`)."
    )))
}

pub(super) fn required_timestamp(
    args: &Map<String, Value>,
    field: &str,
) -> Result<i64, ToolResult> {
    let Some(value) = args.get(field) else {
        return Err(ToolResult::error(format!(
            "Give `{field}` as a Unix epoch timestamp or RFC 3339 string."
        )));
    };
    parse_timestamp_value(value, field)
}

pub(super) fn optional_timestamp(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<i64>, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => parse_timestamp_value(value, field).map(Some),
    }
}

pub(super) fn required_schedule(
    args: &Map<String, Value>,
    field: &str,
) -> Result<TriggerSchedule, ToolResult> {
    let Some(value) = args.get(field) else {
        return Err(ToolResult::error(format!(
            "Give `{field}` as a schedule object (`at`, `every`, or `cron`)."
        )));
    };
    let schedule: TriggerSchedule = serde_json::from_value(value.clone())
        .map_err(|error| ToolResult::error(format!("Invalid `{field}`: {error}")))?;
    validate_schedule(&schedule)?;
    Ok(schedule)
}

fn validate_schedule(schedule: &TriggerSchedule) -> Result<(), ToolResult> {
    match schedule {
        TriggerSchedule::At { time, .. } => {
            let trimmed = time.trim();
            let valid = trimmed
                .split_once(':')
                .and_then(|(h, m)| Some((h.parse::<u8>().ok()?, m.parse::<u8>().ok()?)))
                .is_some_and(|(h, m)| h < 24 && m < 60);
            if !valid {
                return Err(ToolResult::error(
                    "`schedule.time` must be `HH:MM` in 24-hour format.",
                ));
            }
        }
        TriggerSchedule::Every { interval } => {
            if interval.trim().is_empty() {
                return Err(ToolResult::error("`schedule.interval` cannot be empty."));
            }
        }
        TriggerSchedule::Cron { expr, .. } => {
            if expr.split_whitespace().count() != 5 {
                return Err(ToolResult::error(
                    "`schedule.expr` must be a 5-field cron expression.",
                ));
            }
        }
    }
    Ok(())
}
