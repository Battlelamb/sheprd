//! Plan credit for one chat, as every client shows it: what a prompt costs
//! at the chat's model and thinking level, what the chat and the last hour
//! used, each other choice's factor, and a lighter or stronger model for
//! the draft. The desktop draws it from its own estimate; the phone API
//! sends it as JSON, so both apps show the same numbers.
//!
//! It takes the chat's settings as plain ids and names, so it needs no chat
//! protocol types.

mod need;

pub use super::estimate::PaceWindow;
use super::estimate::{
    DayUse, Estimate, Factor, ProviderFit, SessionSpend, WindowPace, empty_day, local_offset,
    provider,
};
pub use need::{Need, need};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A select setting of the chat, such as its model or thinking level.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub id: String,
    pub current: String,
    /// Each choice's id and name.
    pub choices: Vec<(String, String)>,
}

impl Setting {
    fn current_name(&self) -> &str {
        self.choices
            .iter()
            .find(|(id, _)| *id == self.current)
            .map_or(self.current.as_str(), |(_, name)| name.as_str())
    }
}

/// What the chat runs and says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chat {
    /// The chat's agent display name, such as `Claude` or `Antigravity`.
    pub agent: Option<String>,
    pub model: Option<Setting>,
    pub effort: Option<Setting>,
    /// The agent's session id (the index's `native_id`).
    pub session: Option<String>,
    /// Whether the agent waits for a prompt; suggestions wait for it.
    pub idle: bool,
}

/// A share of the 5-hour window, or API dollars while the plan is not
/// measured, ready to show.
pub fn amount(percent: Option<f64>, dollars: f64) -> String {
    match percent {
        Some(percent) if percent < 0.1 => "<0.1%".to_owned(),
        Some(percent) if percent < 10. => format!("{percent:.1}%"),
        Some(percent) => format!("{percent:.0}%"),
        None if dollars < 0.01 => "<$0.01".to_owned(),
        None => format!("${dollars:.2}"),
    }
}

/// A processed token count ready to show, such as `450K tok` or `1.2M tok`.
pub fn tokens(count: i64) -> String {
    format!("{} tok", crate::usage::share::compact(count.max(0)))
}

/// How sure the numbers are.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// The plan and this model and thinking level were measured.
    Measured,
    /// The plan's average was measured; this model or level is estimated.
    Partly,
    /// API prices only, until the plan's usage was read enough times.
    Estimated,
    /// Read directly from the plan's usage windows without per-token fitting.
    Plan,
    /// Token counts only, without API pricing or plan-window fitting.
    Tokens,
    /// This provider is not supported for plan usage yet.
    Unsupported,
}

/// What a chat used.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Spent {
    pub amount: String,
    /// At API prices, such as `$0.88`.
    pub dollars: String,
}

/// Another choice worth taking for the draft.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Suggestion {
    pub need: Need,
    /// The setting and choice to send to switch.
    pub option: String,
    pub choice: String,
    pub name: String,
    /// Such as `0.4×`, or `~0.4×` while estimated.
    pub factor: String,
}

/// How fast a plan's budget window (usually weekly) is being spent, ready to
/// show.
pub fn pace_rate(ratio: f64) -> String {
    if ratio < 0.1 {
        "<0.1×".to_owned()
    } else if ratio < 10. {
        format!("{ratio:.1}×")
    } else {
        format!("{ratio:.0}×")
    }
}

/// `47m`, `2h 53m`, `1d 4h`: the coarsest two units that still say when,
/// matching `sheprd_usage::model::countdown`.
pub fn countdown(seconds: i64) -> String {
    let minutes = u64::try_from(seconds.max(0)).unwrap_or(0).div_ceil(60);
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, _) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h"),
    }
}

/// How fast the plan's budget window (usually weekly) is being used compared
/// to an even pace across it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Pace {
    /// Pace multiplier against an even spend across the window, such as
    /// `1.5×` or `0.6×`. Above `1×` means running out before reset.
    pub rate: String,
    /// Numeric multiplier (`1.5` for `1.5×`), so clients can judge whether
    /// the plan is ahead of pace without parsing `rate`.
    pub ratio: f64,
    /// Which window this pace measures (`weekly`, `monthly`, `daily`, or
    /// `session`).
    pub window: PaceWindow,
    /// Time until the window runs out at this pace (such as `1d 4h`), when
    /// ahead of pace and not yet spent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_out: Option<String>,
    /// Time until the window resets (such as `3d 12h`).
    pub resets_in: String,
    /// Whether the window is already at 100% used.
    #[serde(default)]
    pub exhausted: bool,
}

fn pace_of(pace: WindowPace) -> Pace {
    let resets_in = countdown(pace.resets_in_s);
    let exhausted = pace.used >= 100.;
    let runs_out = (!exhausted)
        .then_some(pace.runs_out_s)
        .flatten()
        .map(countdown)
        .filter(|out| out != &resets_in);
    Pace {
        rate: pace_rate(pace.ratio),
        ratio: pace.ratio,
        window: pace.window,
        runs_out,
        resets_in,
        exhausted,
    }
}

/// Everything a client shows about one chat's plan credit.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ChatCredit {
    /// The priced family the chat's model runs, such as `claude-opus-5-5`.
    pub family: String,
    /// One prompt at the current model and thinking level.
    pub prompt: Option<String>,
    pub chat: Option<Spent>,
    pub hour: String,
    pub basis: Basis,
    /// Stretches between plan reads the fit used.
    pub spans: usize,
    /// Each other choice's factor against the current one, by setting id
    /// then choice id, such as `{"model": {"sonnet": "~0.4×"}}`.
    pub factors: BTreeMap<String, BTreeMap<String, String>>,
    pub suggestion: Option<Suggestion>,
    /// Pace against the plan's budget window (usually weekly), when a fresh
    /// read covers enough of the window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace: Option<Pace>,
    /// The provider's use in each of the last 24 clock hours, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<Day>,
}

/// The last 24 clock hours of use, oldest first, ready to show as bars.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Day {
    /// The whole day, such as `$12.40` or `38%`.
    pub total: String,
    pub hours: Vec<Hour>,
}

/// One clock hour's use.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Hour {
    /// Unix milliseconds when the hour began.
    pub start: i64,
    /// The bar's height in the day's unit, percent or API dollars.
    pub used: f64,
    /// `used` ready to show, such as `$2.20` or `4.5%`.
    pub amount: String,
}

fn day_of(day: &DayUse) -> Option<Day> {
    if day.hours.is_empty() {
        return None;
    }
    let show = |used: f64| {
        if day.tokens {
            tokens(used.round() as i64)
        } else if used <= 0. {
            if day.percent { "0%" } else { "$0.00" }.to_owned()
        } else if day.percent {
            amount(Some(used), 0.)
        } else {
            amount(None, used)
        }
    };
    let total: f64 = day.hours.iter().map(|hour| hour.used).sum();
    Some(Day {
        total: show(total),
        hours: day
            .hours
            .iter()
            .map(|hour| Hour {
                start: hour.start,
                used: hour.used,
                amount: show(hour.used),
            })
            .collect(),
    })
}

/// The family and thinking level `chat` runs now.
pub fn selection(chat: &Chat, estimate: &Estimate) -> Option<(String, Option<String>)> {
    let model = chat.model.as_ref()?;
    let family = estimate.family(&model.current, model.current_name())?;
    Some((
        family,
        chat.effort.as_ref().map(|effort| effort.current.clone()),
    ))
}

/// What `choice` of the model or thinking setting would use against the
/// chat's current choices; `None` for the current one or one that cannot
/// be told.
pub fn factor(
    chat: &Chat,
    estimate: &Estimate,
    model_setting: bool,
    choice: (&str, &str),
) -> Option<Factor> {
    let (family, effort) = selection(chat, estimate)?;
    let from = (family.as_str(), effort.as_deref());
    if model_setting {
        let other = estimate.family(choice.0, choice.1)?;
        if other == family {
            return None;
        }
        estimate.factor(from, (&other, effort.as_deref()))
    } else {
        if Some(choice.0) == effort.as_deref() {
            return None;
        }
        estimate.factor(from, (&family, Some(choice.0)))
    }
}

/// Provider id for a chat's own dedicated agent (`Antigravity` -> `"antigravity"`),
/// returning `None` for multi-provider harnesses (`Pi`, `Omp`, `OpenCode`) whose
/// provider comes from the selected model.
fn agent_provider(agent: &str) -> Option<String> {
    let lower = agent.trim().to_ascii_lowercase();
    match lower.as_str() {
        "" | "pi" | "omp" | "opencode" => None,
        "github copilot" => Some("copilot".to_owned()),
        _ => Some(lower),
    }
}

/// Explicit provider prefix in a model id whose billing plan differs from the
/// underlying model maker (such as `github-copilot/gpt-6.1-sol` -> `"copilot"`).
fn explicit_provider(model_id: &str) -> Option<&'static str> {
    let lower = model_id.trim().to_ascii_lowercase();
    if lower.starts_with("github-copilot/") {
        Some("copilot")
    } else {
        None
    }
}

fn spent_of(spend: &SessionSpend) -> Option<Spent> {
    if spend.percent.is_some() || spend.dollars > 0. {
        Some(Spent {
            amount: amount(spend.percent, spend.dollars),
            dollars: format!("${:.2}", spend.dollars),
        })
    } else if spend.tokens > 0 {
        Some(Spent {
            amount: tokens(spend.tokens),
            dollars: String::new(),
        })
    } else {
        None
    }
}

struct Resolved<'a> {
    fit: &'a ProviderFit,
    priced: Option<(String, Option<String>)>,
}

fn resolve<'a>(chat: &Chat, estimate: &'a Estimate) -> Option<Resolved<'a>> {
    if let Some(agent_id) = chat.agent.as_deref().and_then(agent_provider)
        && let Some(fit) = estimate.provider(&agent_id)
    {
        let priced = selection(chat, estimate)
            .filter(|(family, _)| provider(family) == Some(agent_id.as_str()));
        return Some(Resolved { fit, priced });
    }
    if let Some(prefix_provider) = chat
        .model
        .as_ref()
        .and_then(|model| explicit_provider(&model.current))
    {
        return estimate
            .provider(prefix_provider)
            .map(|fit| Resolved { fit, priced: None });
    }
    if let Some((family, effort)) = selection(chat, estimate)
        && let Some(fit) = provider(&family).and_then(|name| estimate.provider(name))
    {
        return Some(Resolved {
            fit,
            priced: Some((family, effort)),
        });
    }
    let fit = chat
        .model
        .as_ref()
        .and_then(|model| provider(&model.current))
        .and_then(|name| estimate.provider(name))?;
    Some(Resolved { fit, priced: None })
}

fn fallback_day(estimate: &Estimate, percent: bool, is_tokens: bool) -> Option<Day> {
    day_of(&empty_day(
        (estimate.at, local_offset(estimate.at)),
        percent,
        is_tokens,
    ))
}

/// `chat`'s plan credit from `estimate`, with a suggestion for `draft`.
pub fn credit(chat: &Chat, estimate: &Estimate, draft: &str) -> Option<ChatCredit> {
    if chat.agent.is_none() && chat.model.is_none() && chat.session.is_none() {
        return None;
    }
    let session_spend = chat
        .session
        .as_deref()
        .and_then(|session| estimate.session(session));
    let Some(Resolved { fit, priced }) = resolve(chat, estimate) else {
        let untracked_tokens =
            session_spend.is_some_and(|spend| spend.provider.is_empty() && spend.tokens > 0);
        let day = if untracked_tokens && !estimate.other_day.hours.is_empty() {
            day_of(&estimate.other_day)
        } else {
            fallback_day(estimate, false, true)
        };
        return Some(ChatCredit {
            family: chat
                .model
                .as_ref()
                .map(|model| model.current.clone())
                .or_else(|| chat.agent.clone())
                .unwrap_or_default(),
            prompt: None,
            chat: session_spend
                .filter(|spend| spend.tokens > 0)
                .map(|spend| Spent {
                    amount: tokens(spend.tokens),
                    dollars: String::new(),
                }),
            hour: if untracked_tokens && estimate.other_hour_tokens > 0 {
                tokens(estimate.other_hour_tokens)
            } else {
                String::new()
            },
            basis: Basis::Unsupported,
            spans: 0,
            factors: BTreeMap::new(),
            suggestion: None,
            pace: None,
            day,
        });
    };
    let Some((family, effort)) = priced else {
        let use_plan_percent = fit.day.percent || fit.last_hour.is_some();
        let (chat_spent, hour, basis, day) = if use_plan_percent {
            // Leave `hour` unavailable when plan reads lack the anchor required
            // by `last_hour`, rather than substituting a partial clock-hour bucket.
            let hour = fit.last_hour.map_or_else(String::new, |last| {
                if last <= 0. {
                    "0%".to_owned()
                } else {
                    amount(Some(last), 0.)
                }
            });
            (
                session_spend.and_then(spent_of),
                hour,
                Basis::Plan,
                day_of(&fit.day).or_else(|| fallback_day(estimate, true, false)),
            )
        } else {
            let spent = session_spend
                .filter(|spend| spend.tokens > 0)
                .map(|spend| Spent {
                    amount: tokens(spend.tokens),
                    dollars: String::new(),
                });
            let day = if !fit.day_tokens.hours.is_empty() {
                day_of(&fit.day_tokens)
            } else {
                fallback_day(estimate, false, true)
            };
            (spent, tokens(fit.last_hour_tokens), Basis::Tokens, day)
        };
        return Some(ChatCredit {
            family: chat
                .model
                .as_ref()
                .map(|model| model.current.clone())
                .unwrap_or_else(|| fit.provider.clone()),
            prompt: None,
            chat: chat_spent,
            hour,
            basis,
            spans: fit.spans,
            factors: BTreeMap::new(),
            suggestion: None,
            pace: fit.pace.map(pace_of),
            day,
        });
    };
    let turn = estimate.turn(&family, effort.as_deref());
    let mut factors = BTreeMap::new();
    for (setting, is_model) in [(&chat.model, true), (&chat.effort, false)] {
        let Some(setting) = setting else {
            continue;
        };
        let labels: BTreeMap<String, String> = setting
            .choices
            .iter()
            .filter_map(|(id, name)| {
                let factor = factor(chat, estimate, is_model, (id, name))?;
                Some((id.clone(), factor.label()))
            })
            .collect();
        if !labels.is_empty() {
            factors.insert(setting.id.clone(), labels);
        }
    }
    let hour = if fit.last_hour.is_some() || fit.last_hour_dollars > 0. || fit.last_hour_tokens == 0
    {
        amount(fit.last_hour, fit.last_hour_dollars)
    } else {
        tokens(fit.last_hour_tokens)
    };
    Some(ChatCredit {
        prompt: turn.map(|turn| amount(turn.percent, turn.dollars)),
        chat: session_spend.and_then(spent_of),
        hour,
        basis: match fit.per_dollar {
            Some(_) if turn.is_some_and(|turn| turn.measured) => Basis::Measured,
            Some(_) => Basis::Partly,
            None => Basis::Estimated,
        },
        spans: fit.spans,
        suggestion: suggestion(chat, estimate, draft),
        factors,
        family,
        pace: fit.pace.map(pace_of),
        day: day_of(&fit.day)
            .or_else(|| fallback_day(estimate, fit.per_dollar.is_some(), fit.day.tokens)),
    })
}

/// A lighter model for a light draft, the smallest step down that saves
/// about half; a stronger one for deep work, the smallest step up.
pub fn suggestion(chat: &Chat, estimate: &Estimate, draft: &str) -> Option<Suggestion> {
    if !chat.idle {
        return None;
    }
    let need = need(draft)?;
    let model = chat.model.as_ref()?;
    let factors = model
        .choices
        .iter()
        .filter_map(|(id, name)| Some((id, name, factor(chat, estimate, true, (id, name))?)));
    let (choice, name, factor) = match need {
        Need::Light => factors
            .filter(|(_, _, factor)| factor.ratio <= 0.6)
            .max_by(|a, b| a.2.ratio.total_cmp(&b.2.ratio)),
        Need::Deep => factors
            .filter(|(_, _, factor)| factor.ratio >= 1.2)
            .min_by(|a, b| a.2.ratio.total_cmp(&b.2.ratio)),
    }?;
    Some(Suggestion {
        need,
        option: model.id.clone(),
        choice: choice.clone(),
        name: name.clone(),
        factor: factor.label(),
    })
}

#[cfg(test)]
mod tests;
