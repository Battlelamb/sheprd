//! What a notification about a Herdr 2 agent says, and its tag. The title
//! names the agent, the body its task over its place, as a Herdr 1 notice's
//! does. The app and the daemon both write it here, each through its own
//! catalog of the app's messages, so a banner reads the same whoever posts
//! it.

use crate::news::News;
use sheprd_backend::TerminalId;
use sheprd_client::text::safe_text;

/// Untrusted titles and labels are cut here, as a Herdr 1 notice's are.
pub const TEXT_LIMIT: usize = 160;
/// A host's label is cut here before it leads the place line.
pub const HOST_LIMIT: usize = 80;
/// What starts the tag of a notification about a herdr-core terminal.
const CORE_TAG: &str = "herdr-core:";

/// The hidden argument that makes the app's executable post one
/// notification read as JSON from its input, and exit. On macOS only the
/// app's own executable may post as the app; Windows names its toasts after
/// it too.
pub const POST_HELPER: &str = "__notification-post";

/// A notification as the daemon hands it to the app's executable.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Notification {
    pub tag: String,
    pub title: String,
    pub body: String,
}

impl Notification {
    /// The largest one the app reads, well above any the daemon writes.
    pub const MAX_BYTES: usize = 16 * 1024;
}

/// The messages a notification is written with, in the reader's language.
pub trait Localize {
    /// Message `id` with its string arguments.
    fn message(&self, id: &str, args: &[(&str, &str)]) -> String;
}

/// The tag of `terminal`'s notification: one per terminal, so a newer change
/// replaces an older one where the platform supports it, whoever posted it.
pub fn tag(terminal: &TerminalId) -> String {
    format!("{CORE_TAG}{terminal}")
}

/// The terminal a tag [`tag`] wrote names; `None` for any other tag.
pub fn terminal_of(tag: &str) -> Option<TerminalId> {
    TerminalId::new(tag.strip_prefix(CORE_TAG)?).ok()
}

/// The title of `news` about `agent`.
pub fn title(news: News, agent: &str, localize: &impl Localize) -> String {
    let id = match news {
        News::NeedsYou => "core-notifications-needs-you",
        News::Finished => "core-notifications-finished",
    };
    localize.message(id, &[("agent", agent)])
}

/// What a notification calls an agent that reports no name.
pub fn unnamed_agent(localize: &impl Localize) -> String {
    localize.message("core-notifications-agent", &[])
}

/// What an agent that needs the user waits for, when its chat says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask<'a> {
    /// Leave to do something, which the text names.
    Approval(&'a str),
    /// An answer to the question in the text.
    Question(&'a str),
}

/// A notification's title and body, before the host leads its place line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub title: String,
    pub body: Option<String>,
}

/// What a notification about `news` says. A finished turn leads with the
/// task and says who finished it where below, so the banner reads as the
/// work it is about. An agent that needs the user says what it waits for,
/// with the request itself in the body when its chat told it (`ask`), so
/// it can be answered from the banner. Without either, the agent leads,
/// over its task and place.
pub fn compose(
    news: News,
    ask: Option<Ask<'_>>,
    agent: &str,
    task: Option<&str>,
    place: Option<&str>,
    localize: &impl Localize,
) -> Text {
    let request = |id: &str, text: &str| {
        let text = one_line(text);
        Text {
            title: localize.message(id, &[("agent", agent)]),
            body: lines([(!text.is_empty()).then_some(text.as_str()), place]),
        }
    };
    match (news, ask) {
        (News::NeedsYou, Some(Ask::Approval(text))) => request("core-notifications-approval", text),
        (News::NeedsYou, Some(Ask::Question(text))) => request("core-notifications-question", text),
        (News::Finished, _) => match task_of(task, agent) {
            Some(task) => {
                let who = title(news, agent, localize);
                let line = match place {
                    Some(place) => format!("{who} · {place}"),
                    None => who,
                };
                Text {
                    title: task,
                    body: Some(line),
                }
            }
            None => Text {
                title: title(news, agent, localize),
                body: place.map(str::to_owned),
            },
        },
        (News::NeedsYou, None) => Text {
            title: title(news, agent, localize),
            body: text(task, agent, place),
        },
    }
}

/// The host before the place, so the banner says which computer it is.
pub fn hosted(host: Option<&str>, place: Option<&str>) -> Option<String> {
    match (host, place) {
        (Some(host), Some(place)) => Some(format!("{host} · {place}")),
        (Some(text), None) | (None, Some(text)) => Some(text.to_owned()),
        (None, None) => None,
    }
}

/// The task as a notification shows it: safe, trimmed, and only when it
/// says more than the agent's name.
fn task_of(task: Option<&str>, agent: &str) -> Option<String> {
    task.map(|task| safe_text(task, TEXT_LIMIT))
        .map(|task| task.trim().to_owned())
        .filter(|task| !task.is_empty() && task != agent)
}

/// Untrusted request text on one line: banners show two or three lines, and
/// the request's must not push the place out of view.
fn one_line(text: &str) -> String {
    let text = safe_text(text, TEXT_LIMIT);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn lines<const N: usize>(parts: [Option<&str>; N]) -> Option<String> {
    let parts: Vec<&str> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// The body's lines: the terminal's own title, when it says more than the
/// agent's name, over the agent's place.
pub fn text(task: Option<&str>, agent: &str, place: Option<&str>) -> Option<String> {
    let task = task_of(task, agent);
    match (task, place) {
        (Some(task), Some(place)) => Some(format!("{task}\n{place}")),
        (Some(text), None) => Some(text),
        (None, Some(place)) => Some(place.to_owned()),
        (None, None) => None,
    }
}

/// Where an agent works: its tab's workspace, and the tab's title when it
/// has one.
pub fn place(workspace: Option<&str>, tab: Option<&str>) -> Option<String> {
    let tab = tab.map(str::trim).filter(|title| !title.is_empty());
    let place = match (workspace, tab) {
        (Some(workspace), Some(tab)) => format!("{workspace} · {tab}"),
        (Some(workspace), None) => workspace.to_owned(),
        (None, Some(tab)) => tab.to_owned(),
        (None, None) => return None,
    };
    Some(safe_text(&place, TEXT_LIMIT))
}

/// The host leads the body's last line, which names the agent's place, so
/// the task above it stays visible in a two-line banner.
pub fn body(label: Option<&str>, body: Option<&str>) -> String {
    match (label, body) {
        (Some(label), Some(body)) => match body.rsplit_once('\n') {
            Some((task, place)) => format!("{task}\n{label} · {place}"),
            None => format!("{label} · {body}"),
        },
        (Some(text), None) | (None, Some(text)) => text.to_owned(),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
