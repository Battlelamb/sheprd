//! The `credit` cases: a Claude chat on Opus at a high thinking level, with
//! a learned plan credit estimate, so the composer shows what a prompt, the
//! chat, and the last hour cost, and the menus show each choice's factor.
// i18n: data

use gpui::App;
use sheprd_chat_protocol::{
    Choice, ConfigOption, OptionCategory, OptionKind, SessionInfo, Transcript, Usage,
};
use sheprd_traces::{
    credit::{
        PlanRead,
        estimate::{Reply, estimate},
    },
    usage::{Speed, Tokens},
};

const SESSION: &str = "credit-preview";
const HOUR: i64 = 60 * 60 * 1000;

fn select(
    id: &str,
    name: &str,
    category: OptionCategory,
    choices: &[(&str, &str)],
    current: &str,
) -> ConfigOption {
    ConfigOption {
        category,
        description: None,
        id: id.into(),
        kind: OptionKind::Select {
            choices: choices
                .iter()
                .map(|(id, name)| Choice {
                    description: None,
                    group: None,
                    id: (*id).into(),
                    name: (*name).into(),
                })
                .collect(),
            current: current.into(),
        },
        name: name.into(),
    }
}

/// The chat's agent, settings, and session.
pub(super) fn apply(transcript: &mut Transcript) {
    transcript.agent = "Claude".into(); // i18n: data
    transcript.options = vec![
        select(
            "model",
            "Model", // i18n: data
            OptionCategory::Model,
            &[("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")], // i18n: data
            "opus",
        ),
        select(
            "effort",
            "Thinking", // i18n: data
            OptionCategory::ThoughtLevel,
            &[
                ("low", "Low"),       // i18n: data
                ("medium", "Medium"), // i18n: data
                ("high", "High"),     // i18n: data
                ("max", "Max"),       // i18n: data
            ],
            "high",
        ),
    ];
    transcript.session = Some(SessionInfo {
        restored_entries: Default::default(),
        can_steer: false,
        continued: None,
        cwd: Some("/Users/me/code/app".into()), // i18n: data
        id: SESSION.into(),
        title: None,
    });
    transcript.usage = Some(Usage {
        cost: None,
        size: 200_000,
        used: 61_000,
    });
}

/// An estimate learned from three hours of Opus and Sonnet work, where an
/// Opus dollar used 1.6% of the window and a Sonnet dollar 1.2%, with
/// earlier use across the day for the credit line's bars.
pub(super) fn seed(cx: &mut App) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0));
    let start = now - 3 * HOUR;
    let mut replies = Vec::new();
    let mut reads = Vec::new();
    let mut used = 4.;
    for span in 0..18_i64 {
        let from = start + span * 10 * 60_000;
        reads.push(read(from, used, now));
        for (model, count, weight) in [
            ("claude-opus-5-5", 3 + span % 4, 1.6),
            ("claude-sonnet-5", 2 + (span * 3) % 5, 1.2),
        ] {
            for n in 0..count {
                let reply = Reply {
                    at: from + (n + 1) * 30_000,
                    session: SESSION.into(),
                    model: model.into(),
                    speed: Speed::Standard,
                    tokens: Tokens {
                        input: 400,
                        cache_read: 60_000,
                        cache_write_5m: 3_000,
                        output: 1_800,
                        ..Tokens::default()
                    },
                };
                used += weight
                    * sheprd_traces::usage::price::price(model).map_or(0., |price| {
                        price.cost(&reply.tokens, Speed::Standard).total()
                    });
                replies.push(reply);
            }
        }
    }
    reads.push(read(start + 18 * 10 * 60_000, used, now));
    // Earlier in the day, other chats with no plan reads: the day's bars
    // price them, a quiet night between a morning and an afternoon.
    for hour in 4..24_i64 {
        let count =
            [0, 0, 1, 3, 6, 9, 5, 2, 4, 8, 12, 7, 3, 0, 0, 0, 0, 0, 1, 2][hour as usize - 4];
        for n in 0..count {
            replies.push(Reply {
                at: now - hour * HOUR + n * 4 * 60_000,
                session: "credit-preview-earlier".into(),
                model: "claude-opus-5-5".into(),
                speed: Speed::Standard,
                tokens: Tokens {
                    input: 400,
                    cache_read: 60_000,
                    cache_write_5m: 3_000,
                    output: 1_800,
                    ..Tokens::default()
                },
            });
        }
    }
    // Halfway through the 7-day week with 75% used: 1.5× weekly pace, runs out in 1d 4h.
    let week_s = 7 * 86_400;
    reads.push(PlanRead {
        at: now,
        host: "local".into(),
        provider: "claude".into(),
        account: None,
        window: "weekly".into(),
        used: 75.,
        resets_at: Some(now + week_s * 500),
        length_s: Some(week_s),
    });
    replies.sort_by_key(|reply| reply.at);
    crate::usage::credit::set(estimate(&reads, &[], &replies, now), cx);
}

fn read(at: i64, used: f64, now: i64) -> PlanRead {
    PlanRead {
        at,
        host: "local".into(),
        provider: "claude".into(),
        account: None,
        window: "session".into(),
        used,
        resets_at: Some(now + 2 * HOUR),
        length_s: Some(5 * 3600),
    }
}

/// An Antigravity chat on Gemini Neon backed by plan reads only.
pub(super) fn apply_plan(transcript: &mut Transcript) {
    transcript.agent = "Antigravity".into(); // i18n: data
    transcript.options = vec![
        select(
            "model",
            "Model", // i18n: data
            OptionCategory::Model,
            &[
                ("gemini-4-neon", "Gemini Neon"),     // i18n: data
                ("gemini-4-carbon", "Gemini Carbon"), // i18n: data
            ],
            "gemini-4-neon",
        ),
        select(
            "thought_level",
            "Thinking", // i18n: data
            OptionCategory::ThoughtLevel,
            &[("medium", "Medium"), ("high", "High")], // i18n: data
            "high",
        ),
    ];
    transcript.session = Some(SessionInfo {
        restored_entries: Default::default(),
        can_steer: false,
        continued: None,
        cwd: Some("/Users/me/code/app".into()), // i18n: data
        id: "credit-plan-preview".into(),
        title: None,
    });
}

/// Plan reads for Antigravity over the last 24 hours with a weekly pace.
pub(super) fn seed_plan(cx: &mut App) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0));
    let session_s = 5 * 3600;
    let week_s = 7 * 86_400;
    let session_window = "usage-antigravity-window(cadence=session,group=Gemini,name=)"; // i18n: data
    let mut reads = Vec::new();
    let hourly = [
        0.0, 0.0, 0.4, 1.2, 2.0, 1.5, 0.8, 0.0, 0.6, 1.8, 3.2, 2.4, 1.1, 0.0, 0.0, 0.0, 0.0, 0.5,
        1.4, 2.6, 1.9, 0.9, 1.6, 2.2,
    ];
    let mut used = 2.0;
    for (idx, rise) in hourly.iter().enumerate() {
        let hours_ago = (23 - idx) as i64;
        let base = now - hours_ago * HOUR;
        let window_bucket = idx as i64 / 5;
        let resets_at = now - (23 - (window_bucket * 5 + 4).min(23)) * HOUR + 2 * HOUR;
        if idx % 5 == 0 {
            used = 1.0;
        }
        reads.push(PlanRead {
            at: base - 40 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: session_window.into(),
            used,
            resets_at: Some(resets_at),
            length_s: Some(session_s),
        });
        used = (used + rise).min(95.0);
        reads.push(PlanRead {
            at: base - 10 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: session_window.into(),
            used,
            resets_at: Some(resets_at),
            length_s: Some(session_s),
        });
    }
    reads.push(PlanRead {
        at: now - 2 * 60_000,
        host: "local".into(),
        provider: "antigravity".into(),
        account: None,
        // i18n: data
        window: "usage-antigravity-window(cadence=weekly,group=Gemini,name=)".into(),
        used: 62.0,
        resets_at: Some(now + week_s * 500),
        length_s: Some(week_s),
    });
    crate::usage::credit::set(estimate(&reads, &[], &[], now), cx);
}

/// A Pi chat on an unpriced/unsupported model showing token usage and bars.
pub(super) fn apply_unsupported(transcript: &mut Transcript) {
    transcript.agent = "Pi".into(); // i18n: data
    transcript.options = vec![select(
        "model",
        "Model", // i18n: data
        OptionCategory::Model,
        &[("qwen3-coder", "Qwen3 Coder")], // i18n: data
        "qwen3-coder",
    )];
    transcript.session = Some(SessionInfo {
        restored_entries: Default::default(),
        can_steer: false,
        continued: None,
        cwd: Some("/Users/me/code/app".into()), // i18n: data
        id: "credit-unsupported-preview".into(),
        title: None,
    });
}

/// Token replies over the last 24 hours for an unsupported provider/model.
pub(super) fn seed_unsupported(cx: &mut App) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0));
    let mut replies = Vec::new();
    let hourly = [
        0, 0, 1, 2, 4, 3, 1, 0, 2, 5, 8, 6, 3, 0, 0, 0, 1, 2, 4, 7, 5, 3, 4, 6,
    ];
    for (idx, count) in hourly.iter().enumerate() {
        let hours_ago = (23 - idx) as i64;
        for n in 0..*count {
            let session = if hours_ago == 0 {
                "credit-unsupported-preview"
            } else {
                "credit-unsupported-earlier"
            };
            replies.push(Reply {
                at: now - hours_ago * HOUR - (n as i64 + 1) * 4 * 60_000,
                session: session.into(),
                model: "qwen3-coder".into(),
                speed: Speed::Standard,
                tokens: Tokens {
                    input: 85_000,
                    output: 15_000,
                    ..Tokens::default()
                },
            });
        }
    }
    replies.sort_by_key(|reply| reply.at);
    crate::usage::credit::set(estimate(&[], &[], &replies, now), cx);
}
