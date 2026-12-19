#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::{
    credit::{
        PlanRead,
        estimate::{Reply, estimate},
    },
    usage::{Speed, Tokens},
};

const HOUR: i64 = 60 * 60 * 1000;
const OPUS: &str = "claude-opus-5-5";
const SONNET: &str = "claude-sonnet-5";

fn setting(id: &str, choices: &[(&str, &str)], current: &str) -> Setting {
    Setting {
        id: id.into(),
        current: current.into(),
        choices: choices
            .iter()
            .map(|(id, name)| ((*id).into(), (*name).into()))
            .collect(),
    }
}

pub(crate) fn chat(model: &str, effort: &str) -> Chat {
    Chat {
        agent: None,
        model: Some(setting(
            "model",
            &[("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")],
            model,
        )),
        effort: Some(setting(
            "effort",
            &[("low", "Low"), ("high", "High"), ("max", "Max")],
            effort,
        )),
        session: Some("s1".into()),
        idle: true,
    }
}

/// An hour of Opus work in session `s1`, and plan reads every ten minutes
/// where one API dollar used 2% of the window.
pub(crate) fn learned(now: i64) -> Estimate {
    let replies: Vec<Reply> = (0..20)
        .map(|n| Reply {
            at: now - HOUR + n * 3 * 60_000,
            session: "s1".into(),
            model: OPUS.into(),
            speed: Speed::Standard,
            tokens: Tokens {
                input: 1_000,
                output: 2_000,
                ..Tokens::default()
            },
        })
        .collect();
    let reads: Vec<PlanRead> = (0..=6)
        .map(|n| {
            let at = now - HOUR - 60_000 + n * 10 * 60_000;
            let dollars: f64 = replies
                .iter()
                .filter(|reply| reply.at <= at)
                .map(|_| 0.044)
                .sum();
            PlanRead {
                at,
                host: "local".into(),
                provider: "claude".into(),
                account: None,
                window: "session".into(),
                used: 2. * dollars,
                resets_at: Some(now + 3 * HOUR),
                length_s: None,
            }
        })
        .collect();
    estimate(&reads, &[], &replies, now)
}

#[test]
fn a_chat_gets_its_prompt_spend_hour_and_factors() {
    let now = 500 * HOUR;
    let estimate = learned(now);
    let chat = chat("opus", "high");
    assert_eq!(
        selection(&chat, &estimate),
        Some((OPUS.to_owned(), Some("high".to_owned())))
    );
    let credit = credit(&chat, &estimate, "").unwrap();
    assert_eq!(credit.family, OPUS);
    assert!(
        credit.prompt.as_deref().unwrap().ends_with('%'),
        "{credit:?}"
    );
    let spent = credit.chat.as_ref().unwrap();
    assert_eq!(spent.dollars, "$0.88");
    assert_eq!(spent.amount, "1.8%");
    assert!(credit.hour.ends_with('%'));
    assert_eq!(credit.basis, Basis::Partly, "Opus has under $2 measured");
    let models = &credit.factors["model"];
    assert!(!models.contains_key("opus"), "the current choice has none");
    assert_eq!(models["sonnet"], "~0.5×");
    let efforts = &credit.factors["effort"];
    assert!(efforts.contains_key("low") && efforts.contains_key("max"));
    assert!(!efforts.contains_key("high"));
    assert_eq!(credit.suggestion, None, "no draft");
    assert_eq!(estimate.family("sonnet", "Sonnet").as_deref(), Some(SONNET));
}

#[test]
fn a_chat_gets_the_last_day_by_clock_hour() {
    let now = 500 * HOUR;
    let credit = credit(&chat("opus", "high"), &learned(now), "").unwrap();
    let day = credit.day.unwrap();
    assert_eq!(day.hours.len(), 24);
    let running = day.hours[23].start;
    assert!(
        running <= now && now - running < HOUR,
        "the running hour is last"
    );
    let previous = &day.hours[22];
    assert!(
        previous.used > 0. && previous.amount.ends_with('%'),
        "{day:?}"
    );
    assert_eq!(day.hours[0].amount, "0%");
    assert!(day.total.ends_with('%'));
}

#[test]
fn a_light_draft_suggests_a_lighter_model_and_deep_work_a_stronger_one() {
    let estimate = learned(500 * HOUR);
    let light = suggestion(
        &chat("opus", "high"),
        &estimate,
        "fix the typo in the README",
    )
    .unwrap();
    assert_eq!(light.need, Need::Light);
    assert_eq!(
        (light.option.as_str(), light.choice.as_str()),
        ("model", "sonnet")
    );
    assert_eq!(light.name, "Sonnet");
    let deep = suggestion(
        &chat("haiku", "high"),
        &estimate,
        "Investigate why the sync deadlocks under load and design a fix",
    )
    .unwrap();
    assert_eq!(deep.need, Need::Deep);
    assert_eq!(deep.choice, "sonnet", "the smallest step up");
    assert!(suggestion(&chat("haiku", "high"), &estimate, "fix the typo").is_none());
    let mut busy = chat("opus", "high");
    busy.idle = false;
    assert!(suggestion(&busy, &estimate, "fix the typo").is_none());
}

#[test]
fn drafts_are_read_for_light_and_deep_work() {
    assert_eq!(need("rename foo to bar"), Some(Need::Light));
    assert_eq!(need("commit and push"), Some(Need::Light));
    assert_eq!(need("why does the build fail on CI?"), Some(Need::Deep));
    assert_eq!(need("refactor the session module"), Some(Need::Deep));
    assert_eq!(need(&"word ".repeat(400)), Some(Need::Deep));
    assert_eq!(need(""), None);
    assert_eq!(need("/compact"), None, "slash commands are the agent's");
    let middling = "Add a setting for the sidebar width and use it where the sidebar is drawn, \
                    keeping the current default.";
    assert_eq!(need(middling), None, "neither: no suggestion");
    assert_eq!(need("```\nlet x = 1;\n```"), None);
}

#[test]
fn amounts_read_as_shares_or_prices() {
    assert_eq!(amount(Some(0.04), 1.), "<0.1%");
    assert_eq!(amount(Some(0.84), 1.), "0.8%");
    assert_eq!(amount(Some(14.2), 1.), "14%");
    assert_eq!(amount(None, 0.004), "<$0.01");
    assert_eq!(amount(None, 0.42), "$0.42");
}

#[test]
fn an_empty_chat_has_none_and_unsupported_providers_keep_bars_and_tokens() {
    let now = 500 * HOUR;
    let estimate = learned(now);
    assert_eq!(credit(&Chat::default(), &estimate, ""), None);

    // Unsupported provider with no traces still gets the unsupported basis and 24 bars.
    let muse = Chat {
        agent: Some("Muse".into()),
        model: Some(setting("model", &[("muse-1", "Muse 1")], "muse-1")),
        effort: None,
        session: Some("muse-session".into()),
        idle: true,
    };
    let muse_credit = credit(&muse, &estimate, "").unwrap();
    assert_eq!(muse_credit.basis, Basis::Unsupported);
    assert_eq!(muse_credit.chat, None);
    assert!(muse_credit.hour.is_empty());
    let muse_day = muse_credit.day.unwrap();
    assert_eq!(muse_day.hours.len(), 24);
    assert_eq!(muse_day.total, "0 tok");

    // Unsupported provider with local token replies (e.g. Pi on an unpriced model)
    // still shows token usage without cost and 24-hour token bars.
    let replies = [Reply {
        at: now - 10 * 60_000,
        session: "qwen-s1".into(),
        model: "qwen3-coder".into(),
        speed: Speed::Standard,
        tokens: Tokens {
            input: 400_000,
            output: 50_000,
            ..Tokens::default()
        },
    }];
    let token_estimate = self::estimate(&[], &[], &replies, now);
    let pi_qwen = Chat {
        agent: Some("Pi".into()),
        model: Some(setting(
            "model",
            &[("qwen3-coder", "Qwen3 Coder")],
            "qwen3-coder",
        )),
        effort: None,
        session: Some("qwen-s1".into()),
        idle: true,
    };
    let qwen_credit = credit(&pi_qwen, &token_estimate, "").unwrap();
    assert_eq!(qwen_credit.basis, Basis::Unsupported);
    let spent = qwen_credit.chat.as_ref().unwrap();
    assert_eq!(spent.amount, "450K tok");
    assert!(spent.dollars.is_empty());
    assert_eq!(qwen_credit.hour, "450K tok");
    let day = qwen_credit.day.unwrap();
    assert_eq!(day.hours.len(), 24);
    assert_eq!(day.total, "450K tok");
    assert_eq!(day.hours[22].amount, "450K tok");

    let json =
        serde_json::to_value(credit(&chat("opus", "high"), &estimate, "fix the typo").unwrap())
            .unwrap();
    assert_eq!(json["suggestion"]["need"], "light");
    assert_eq!(json["basis"], "partly");
}

#[test]
fn plan_read_only_providers_like_antigravity_get_hour_pace_and_day_bars() {
    let now = 500 * HOUR;
    let week_s = 7 * 86_400;
    let session_s = 5 * 3600;
    let reads = [
        PlanRead {
            at: now - 70 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: "usage-antigravity-window(cadence=session,group=Gemini,name=)".into(),
            used: 4.0,
            resets_at: Some(now + 3 * HOUR),
            length_s: Some(session_s),
        },
        PlanRead {
            at: now - 20 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: "usage-antigravity-window(cadence=session,group=Gemini,name=)".into(),
            used: 6.5,
            resets_at: Some(now + 3 * HOUR),
            length_s: Some(session_s),
        },
        PlanRead {
            at: now - 5 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: "usage-antigravity-window(cadence=session,group=Gemini,name=)".into(),
            used: 7.5,
            resets_at: Some(now + 3 * HOUR),
            length_s: Some(session_s),
        },
        PlanRead {
            at: now - 5 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: "usage-antigravity-window(cadence=weekly,group=Gemini,name=)".into(),
            used: 60.0,
            resets_at: Some(now + week_s * 500),
            length_s: Some(week_s),
        },
    ];
    let estimate = estimate(&reads, &[], &[], now);
    let agy = Chat {
        agent: Some("Antigravity".into()),
        model: Some(setting(
            "model",
            &[("gemini-4-neon", "Gemini Neon")],
            "gemini-4-neon",
        )),
        effort: None,
        session: Some("agy-1".into()),
        idle: true,
    };
    let credit = credit(&agy, &estimate, "").unwrap();
    assert_eq!(credit.basis, Basis::Plan);
    assert_eq!(credit.hour, "3.5%");
    let pace = credit.pace.unwrap();
    assert_eq!(pace.window, PaceWindow::Weekly);
    assert_eq!(pace.rate, "1.2×");
    let day = credit.day.unwrap();
    assert_eq!(day.hours.len(), 24);
    assert!(day.total.ends_with('%'), "{day:?}");
}

#[test]
fn unpriced_model_on_supported_provider_shows_tokens_and_bars() {
    let now = 500 * HOUR;
    let replies = [Reply {
        at: now - 15 * 60_000,
        session: "codex-unpriced".into(),
        model: "gpt-9.9-future".into(),
        speed: Speed::Standard,
        tokens: Tokens {
            input: 800_000,
            output: 200_000,
            ..Tokens::default()
        },
    }];
    let estimate = estimate(&[], &[], &replies, now);
    let codex = Chat {
        agent: Some("Codex".into()),
        model: Some(setting(
            "model",
            &[("gpt-9.9-future", "GPT-9.9 Future")],
            "gpt-9.9-future",
        )),
        effort: None,
        session: Some("codex-unpriced".into()),
        idle: true,
    };
    let credit = credit(&codex, &estimate, "").unwrap();
    assert_eq!(credit.basis, Basis::Tokens);
    assert_eq!(credit.chat.as_ref().unwrap().amount, "1M tok");
    assert_eq!(credit.hour, "1M tok");
    let day = credit.day.unwrap();
    assert_eq!(day.hours.len(), 24);
    assert_eq!(day.total, "1M tok");
}

#[test]
fn copilot_prefix_picks_copilot_plan_over_codex() {
    let now = 500 * HOUR;
    let month_s = 30 * 86_400;
    let reads = [
        PlanRead {
            at: now - 70 * 60_000,
            host: "local".into(),
            provider: "copilot".into(),
            account: None,
            window: "usage-copilot-premium".into(),
            used: 40.0,
            resets_at: Some(now + month_s * 500),
            length_s: Some(month_s),
        },
        PlanRead {
            at: now - 5 * 60_000,
            host: "local".into(),
            provider: "copilot".into(),
            account: None,
            window: "usage-copilot-premium".into(),
            used: 42.0,
            resets_at: Some(now + month_s * 500),
            length_s: Some(month_s),
        },
    ];
    let replies = [Reply {
        at: now - 10 * 60_000,
        session: "codex-other".into(),
        model: "gpt-6.1-sol".into(),
        speed: Speed::Standard,
        tokens: Tokens {
            input: 100_000,
            output: 20_000,
            ..Tokens::default()
        },
    }];
    let est = estimate(&reads, &[], &replies, now);
    let pi_copilot = Chat {
        agent: Some("Pi".into()),
        model: Some(setting(
            "model",
            &[("github-copilot/gpt-6.1-sol", "GPT-6.1 Sol")],
            "github-copilot/gpt-6.1-sol",
        )),
        effort: None,
        session: Some("pi-copilot-1".into()),
        idle: true,
    };
    let credit = credit(&pi_copilot, &est, "").unwrap();
    assert_eq!(credit.basis, Basis::Plan);
    assert_eq!(credit.hour, "2.0%");
    assert_eq!(credit.pace.unwrap().window, PaceWindow::Monthly);

    // Without a Copilot plan fit, github-copilot/* must not fall back to Codex.
    let codex_only = estimate(&[], &[], &replies, now);
    let unsupported = credit_for(&pi_copilot, &codex_only);
    assert_eq!(unsupported.basis, Basis::Unsupported);
}

fn credit_for(chat: &Chat, estimate: &Estimate) -> ChatCredit {
    credit(chat, estimate, "").unwrap()
}

#[test]
fn unpriced_work_keeps_token_bars_when_same_provider_has_priced_replies() {
    let now = 500 * HOUR + 30 * 60_000;
    let replies = [
        Reply {
            at: now - 3 * HOUR,
            session: "codex-priced".into(),
            model: "gpt-6.2-astra".into(),
            speed: Speed::Standard,
            tokens: Tokens {
                input: 100_000,
                output: 10_000,
                ..Tokens::default()
            },
        },
        Reply {
            at: now - 10 * 60_000,
            session: "codex-unpriced".into(),
            model: "gpt-9.9-future".into(),
            speed: Speed::Standard,
            tokens: Tokens {
                input: 400_000,
                output: 100_000,
                ..Tokens::default()
            },
        },
    ];
    let est = estimate(&[], &[], &replies, now);
    let unpriced = Chat {
        agent: Some("Codex".into()),
        model: Some(setting(
            "model",
            &[("gpt-9.9-future", "GPT-9.9 Future")],
            "gpt-9.9-future",
        )),
        effort: None,
        session: Some("codex-unpriced".into()),
        idle: true,
    };
    let credit = credit(&unpriced, &est, "").unwrap();
    assert_eq!(credit.basis, Basis::Tokens);
    assert_eq!(credit.chat.as_ref().unwrap().amount, "500K tok");
    assert_eq!(credit.hour, "500K tok");
    let day = credit.day.unwrap();
    assert_eq!(day.hours[23].amount, "500K tok");
    assert_eq!(day.total, "610K tok");
}

#[test]
fn unanchored_plan_reads_leave_last_hour_empty_instead_of_faking_zero() {
    let now = 500 * HOUR + 5 * 60_000;
    let session_s = 5 * 3600;
    let week_s = 7 * 86_400;
    // Reads started 15 minutes ago (at 13:50 and 14:05): no read before 13:05
    // to anchor the rolling hour, and all usage fell in the previous clock hour.
    let reads = [
        PlanRead {
            at: now - 25 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: "usage-antigravity-window(cadence=session,group=Gemini,name=)".into(),
            used: 2.0,
            resets_at: Some(now + 3 * HOUR),
            length_s: Some(session_s),
        },
        PlanRead {
            at: now - 15 * 60_000,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: "usage-antigravity-window(cadence=session,group=Gemini,name=)".into(),
            used: 5.0,
            resets_at: Some(now + 3 * HOUR),
            length_s: Some(session_s),
        },
        PlanRead {
            at: now,
            host: "local".into(),
            provider: "antigravity".into(),
            account: None,
            window: "usage-antigravity-window(cadence=weekly,group=Gemini,name=)".into(),
            used: 55.0,
            resets_at: Some(now + week_s * 500),
            length_s: Some(week_s),
        },
    ];
    let est = estimate(&reads, &[], &[], now);
    let agy = Chat {
        agent: Some("Antigravity".into()),
        model: Some(setting(
            "model",
            &[("gemini-4-neon", "Gemini Neon")],
            "gemini-4-neon",
        )),
        effort: None,
        session: Some("agy-unanchored".into()),
        idle: true,
    };
    let credit = credit(&agy, &est, "").unwrap();
    assert_eq!(credit.basis, Basis::Plan);
    assert!(
        credit.hour.is_empty(),
        "expected empty hour, got {:?}",
        credit.hour
    );
    assert!(credit.pace.is_some());
    assert_eq!(credit.day.unwrap().hours.len(), 24);
}

#[test]
fn pace_formats_over_under_and_exhausted_windows() {
    let now = 1_000 * HOUR;
    let week_s = 7 * 86_400;
    let make = |used: f64| {
        let reads = [PlanRead {
            at: now,
            host: "local".into(),
            provider: "claude".into(),
            account: None,
            window: "weekly".into(),
            used,
            resets_at: Some(now + week_s * 500),
            length_s: Some(week_s),
        }];
        let estimate = estimate(&reads, &[], &[], now);
        credit(&chat("opus", "high"), &estimate, "")
            .unwrap()
            .pace
            .unwrap()
    };

    let fast = make(75.);
    assert_eq!(fast.rate, "1.5×");
    assert_eq!(fast.window, PaceWindow::Weekly);
    assert_eq!(fast.runs_out.as_deref(), Some("1d 4h"));
    assert_eq!(fast.resets_in, "3d 12h");
    assert!(!fast.exhausted);

    let even = make(51.);
    assert_eq!(even.rate, "1.0×");
    assert_eq!(even.runs_out, None, "on-pace does not warn");
    assert!(!even.exhausted);

    let slow = make(30.);
    assert_eq!(slow.rate, "0.6×");
    assert_eq!(slow.runs_out, None);
    assert!(!slow.exhausted);

    let spent = make(100.);
    assert_eq!(spent.rate, "2.0×");
    assert_eq!(spent.runs_out, None);
    assert!(spent.exhausted);

    assert_eq!(pace_rate(0.04), "<0.1×");
    assert_eq!(pace_rate(1.54), "1.5×");
    assert_eq!(pace_rate(12.4), "12×");
    assert_eq!(countdown(47 * 60), "47m");
    assert_eq!(countdown(2 * 3600 + 53 * 60), "2h 53m");
    assert_eq!(countdown(28 * 3600), "1d 4h");
}
