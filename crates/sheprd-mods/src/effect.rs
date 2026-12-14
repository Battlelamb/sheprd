//! What `update` asks the app to do. `sheprd.run`, `sheprd.timer`, and
//! `sheprd.send` build these as plain tables; they leave the mod as data and
//! are checked here.

use crate::{Data, Problem, node::command_named};
use mlua::Value;
use sheprd_commands::Command;
use std::time::Duration;

const MAX_EFFECTS: usize = 16;
/// Timers fire no faster than this, so a mod cannot spin the app.
pub(crate) const MIN_TIMER: Duration = Duration::from_secs(1);
const MAX_TIMER: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest summary `sheprd.send` takes, in characters; data is bounded
/// as any [`Data`] is.
pub const MAX_SUMMARY: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Runs a catalog command, as the palette would.
    Run(Command),
    /// Sends `msg` to `update` once, after `after`.
    Timer { after: Duration, msg: Data },
    /// Hands the agent's chat a result, such as what the person picked in
    /// a component the agent drew in a message. Only such components can;
    /// the app puts it in the chat's message box for the person to send.
    Send { summary: String, data: Data },
    /// Opens the tool card for `call_id` in the active chat.
    ChatInspect(String),
    /// Stops the running background work `call_id` in the active chat.
    ChatStop(String),
    /// Opens an `https://` URL in the user's browser.
    OpenUrl(String),
    /// Drafts a safe fix prompt for review finding `finding_id` in the active chat.
    ChatDraftReview(String),
    /// Refreshes review service insights for the active chat.
    ChatRefreshReviews,
    /// Queues a new review of the active chat's pull request on every
    /// review service that offers reviews.
    ChatTriggerReview,
}

type Found<T> = Result<T, (String, Problem)>;

/// Reads `update`'s second return value: nil or a list of effects.
pub(crate) fn read(value: &Value) -> Found<Vec<Effect>> {
    let table = match value {
        Value::Nil => return Ok(Vec::new()),
        Value::Table(table) => table,
        _ => {
            return Err(expected(
                "effects",
                "a list of sheprd.run, sheprd.timer, or sheprd.send",
            ));
        }
    };
    let length = table.raw_len();
    if length > MAX_EFFECTS {
        let limit = MAX_EFFECTS;
        return Err(("effects".to_owned(), Problem::Entries { limit }));
    }
    (1..=length)
        .map(|index| {
            let at = format!("effects[{index}]");
            let effect = table
                .raw_get::<Value>(index)
                .map_err(|_| expected(&at, "an effect"))?;
            one(&effect, &at)
        })
        .collect()
}

fn one(value: &Value, at: &str) -> Found<Effect> {
    let data = Data::read(value).map_err(|(inner, problem)| (format!("{at}{inner}"), problem))?;
    let Data::Map(mut map) = data else {
        return Err(expected(at, KINDS));
    };
    let kind = map.remove("effect");
    let effect = match kind {
        Some(Data::String(kind)) if kind == "run" => {
            let Some(Data::String(name)) = map.remove("command") else {
                return Err((format!("{at}.command"), Problem::Missing));
            };
            Effect::Run(
                command_named(&name)
                    .ok_or_else(|| (format!("{at}.command"), Problem::Command(name)))?,
            )
        }
        Some(Data::String(kind)) if kind == "timer" => {
            let seconds = match map.remove("after") {
                Some(Data::Integer(seconds)) => seconds as f64,
                Some(Data::Number(seconds)) => seconds,
                _ => return Err((format!("{at}.after"), Problem::Missing)),
            };
            let after = Duration::try_from_secs_f64(seconds)
                .ok()
                .filter(|after| (MIN_TIMER..=MAX_TIMER).contains(after))
                .ok_or_else(|| expected(&format!("{at}.after"), "from 1 to 86400 seconds"))?;
            let msg = map.remove("msg").unwrap_or(Data::Nil);
            Effect::Timer { after, msg }
        }
        Some(Data::String(kind)) if kind == "send" => {
            let summary = match map.remove("summary") {
                Some(Data::String(summary)) => summary,
                None | Some(Data::Nil) => String::new(),
                Some(_) => return Err(expected(&format!("{at}.summary"), "a string")),
            };
            if summary.chars().count() > MAX_SUMMARY {
                return Err(expected(&format!("{at}.summary"), "at most 300 characters"));
            }
            let data = map.remove("data").unwrap_or(Data::Nil);
            if summary.trim().is_empty() && data == Data::Nil {
                return Err((format!("{at}.summary"), Problem::Missing));
            }
            Effect::Send { summary, data }
        }
        Some(Data::String(kind)) if kind == "chat_inspect" => {
            let Some(Data::String(call_id)) = map.remove("call_id") else {
                return Err((format!("{at}.call_id"), Problem::Missing));
            };
            if call_id.trim().is_empty() {
                return Err((format!("{at}.call_id"), Problem::Empty));
            }
            Effect::ChatInspect(call_id)
        }
        Some(Data::String(kind)) if kind == "chat_stop" => {
            let Some(Data::String(call_id)) = map.remove("call_id") else {
                return Err((format!("{at}.call_id"), Problem::Missing));
            };
            if call_id.trim().is_empty() {
                return Err((format!("{at}.call_id"), Problem::Empty));
            }
            Effect::ChatStop(call_id)
        }
        Some(Data::String(kind)) if kind == "open_url" => {
            let Some(Data::String(url)) = map.remove("url") else {
                return Err((format!("{at}.url"), Problem::Missing));
            };
            if !url.starts_with("https://")
                || url.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(expected(
                    &format!("{at}.url"),
                    "an https:// URL without whitespace or control characters",
                ));
            }
            Effect::OpenUrl(url)
        }
        // `*_greptile` are the names from before review services.
        Some(Data::String(kind))
            if kind == "chat_draft_review" || kind == "chat_draft_greptile" =>
        {
            let Some(Data::String(finding_id)) = map.remove("finding_id") else {
                return Err((format!("{at}.finding_id"), Problem::Missing));
            };
            if finding_id.trim().is_empty() {
                return Err((format!("{at}.finding_id"), Problem::Empty));
            }
            Effect::ChatDraftReview(finding_id)
        }
        Some(Data::String(kind))
            if kind == "chat_refresh_reviews" || kind == "chat_refresh_greptile" =>
        {
            Effect::ChatRefreshReviews
        }
        Some(Data::String(kind))
            if kind == "chat_trigger_review" || kind == "chat_trigger_greptile" =>
        {
            Effect::ChatTriggerReview
        }
        _ => return Err(expected(at, KINDS)),
    };
    if let Some(key) = map.into_keys().next() {
        return Err((at.to_owned(), Problem::Unknown(key)));
    }
    Ok(effect)
}

const KINDS: &str = "sheprd.run(...), sheprd.timer(...), sheprd.send(...), or a chat effect";

fn expected(at: &str, expected: &'static str) -> (String, Problem) {
    (at.to_owned(), Problem::Expected { expected })
}
