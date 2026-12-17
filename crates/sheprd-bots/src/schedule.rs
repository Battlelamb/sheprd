//! Strict validation of [`TriggerSchedule`] so broken schedules are rejected at
//! creation time rather than silently failing when `sheprd-automate` evaluates them.

use crate::{Error, Result, TriggerSchedule};
use jiff::tz::TimeZone;

const MIN_INTERVAL_SECS: u64 = 60;
const MAX_INTERVAL_SECS: u64 = 30 * 86_400;
const DAY_NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const MONTH_NAMES: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

pub(crate) fn validate_schedule(schedule: &TriggerSchedule) -> Result<()> {
    match schedule {
        TriggerSchedule::At { time, days, tz } => {
            parse_clock_time(time.trim())?;
            if let Some(raw_days) = days.as_deref()
                && !raw_days.trim().is_empty()
            {
                validate_days(raw_days)?;
            }
            validate_optional_tz(tz.as_deref())
        }
        TriggerSchedule::Every { interval } => {
            let secs = parse_duration_secs(interval)?;
            if !(MIN_INTERVAL_SECS..=MAX_INTERVAL_SECS).contains(&secs) {
                return Err(Error::InvalidInput(format!(
                    "interval `{interval}` must be between 1m and 30d"
                )));
            }
            Ok(())
        }
        TriggerSchedule::Cron { expr, tz } => {
            validate_cron(expr)?;
            validate_optional_tz(tz.as_deref())
        }
    }
}

fn parse_clock_time(text: &str) -> Result<(u8, u8)> {
    let (h, m) = text.split_once(':').ok_or_else(|| {
        Error::InvalidInput(format!(
            "invalid `at` time `{text}` (expected HH:MM in 24-hour format)"
        ))
    })?;
    if h.len() != 2 || m.len() != 2 {
        return Err(Error::InvalidInput(format!(
            "invalid `at` time `{text}` (expected HH:MM in 24-hour format)"
        )));
    }
    let hour = h.parse::<u8>().ok().filter(|v| *v < 24);
    let minute = m.parse::<u8>().ok().filter(|v| *v < 60);
    match (hour, minute) {
        (Some(hour), Some(minute)) => Ok((hour, minute)),
        _ => Err(Error::InvalidInput(format!(
            "invalid `at` time `{text}` (expected 00:00..=23:59)"
        ))),
    }
}

fn validate_days(raw: &str) -> Result<()> {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "daily" | "weekdays" | "weekends") {
        return Ok(());
    }
    let mut count = 0usize;
    for part in lower.split(',') {
        let part = part.trim();
        let (first, last) = match part.split_once('-') {
            Some((a, b)) => (day_index(a, raw)?, day_index(b, raw)?),
            None => {
                let d = day_index(part, raw)?;
                (d, d)
            }
        };
        if first > last {
            return Err(Error::InvalidInput(format!("invalid `days` range `{raw}`")));
        }
        count += 1;
    }
    if count == 0 {
        return Err(Error::InvalidInput(format!("invalid `days` value `{raw}`")));
    }
    Ok(())
}

fn day_index(name: &str, raw: &str) -> Result<u8> {
    DAY_NAMES
        .iter()
        .position(|d| *d == name.trim())
        .and_then(|idx| u8::try_from(idx).ok())
        .ok_or_else(|| Error::InvalidInput(format!("invalid `days` value `{raw}`")))
}

fn parse_duration_secs(raw: &str) -> Result<u64> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(Error::InvalidInput("empty `every` interval".to_owned()));
    }
    let mut total = 0u64;
    let mut number = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
            continue;
        }
        let unit = match ch {
            's' => 1u64,
            'm' => 60,
            'h' => 3_600,
            'd' => 86_400,
            _ => {
                return Err(Error::InvalidInput(format!(
                    "invalid `every` interval `{raw}`"
                )));
            }
        };
        let value = number
            .parse::<u64>()
            .map_err(|_| Error::InvalidInput(format!("invalid `every` interval `{raw}`")))?;
        number.clear();
        let scaled = value
            .checked_mul(unit)
            .ok_or_else(|| Error::InvalidInput(format!("interval `{raw}` overflows")))?;
        total = total
            .checked_add(scaled)
            .ok_or_else(|| Error::InvalidInput(format!("interval `{raw}` overflows")))?;
    }
    if !number.is_empty() || total == 0 {
        return Err(Error::InvalidInput(format!(
            "invalid `every` interval `{raw}`"
        )));
    }
    Ok(total)
}

fn validate_cron(expr: &str) -> Result<()> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(Error::InvalidInput(format!(
            "cron expression `{expr}` must have exactly 5 fields"
        )));
    }
    validate_cron_field(fields[0], 0, 59, None, expr)?;
    validate_cron_field(fields[1], 0, 23, None, expr)?;
    validate_cron_field(fields[2], 1, 31, None, expr)?;
    validate_cron_field(fields[3], 1, 12, Some(&MONTH_NAMES), expr)?;
    validate_cron_field(fields[4], 0, 7, Some(&DAY_NAMES), expr)?;
    Ok(())
}

fn validate_cron_field(
    field: &str,
    min: u8,
    max: u8,
    names: Option<&[&str]>,
    expr: &str,
) -> Result<()> {
    for part in field.split(',') {
        if part.is_empty() {
            return Err(Error::InvalidInput(format!(
                "invalid cron expression `{expr}`"
            )));
        }
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => {
                let step =
                    s.parse::<u8>().ok().filter(|v| *v > 0).ok_or_else(|| {
                        Error::InvalidInput(format!("invalid cron step in `{expr}`"))
                    })?;
                (r, Some(step))
            }
            None => (part, None),
        };
        let _ = step;
        if range == "*" {
            continue;
        }
        if let Some((start_s, end_s)) = range.split_once('-') {
            let start = parse_cron_atom(start_s, min, max, names, expr)?;
            let end = parse_cron_atom(end_s, min, max, names, expr)?;
            if start > end {
                return Err(Error::InvalidInput(format!(
                    "invalid cron range `{range}` in `{expr}`"
                )));
            }
        } else {
            let _ = parse_cron_atom(range, min, max, names, expr)?;
        }
    }
    Ok(())
}

fn parse_cron_atom(atom: &str, min: u8, max: u8, names: Option<&[&str]>, expr: &str) -> Result<u8> {
    if let Ok(val) = atom.parse::<u8>() {
        if (min..=max).contains(&val) {
            return Ok(val);
        }
        return Err(Error::InvalidInput(format!(
            "cron value `{atom}` out of range {min}..={max} in `{expr}`"
        )));
    }
    if let Some(table) = names {
        let lower = atom.to_ascii_lowercase();
        if let Some(idx) = table.iter().position(|n| *n == lower) {
            // Month names start at 1 (jan=1..dec=12); day names start at 1 (mon=1..sun=7).
            return Ok((idx as u8) + 1);
        }
    }
    Err(Error::InvalidInput(format!(
        "invalid cron atom `{atom}` in `{expr}`"
    )))
}

fn validate_optional_tz(tz: Option<&str>) -> Result<()> {
    if let Some(raw) = tz.map(str::trim).filter(|s| !s.is_empty())
        && TimeZone::get(raw).is_err()
    {
        return Err(Error::InvalidInput(format!("unknown time zone `{raw}`")));
    }
    Ok(())
}
