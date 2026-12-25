//! When the desktop chat offers its agent's suggested next messages
//! (`::next`, `docs/rich-chat.md`, Suggested next message) as chips above
//! the composer, as the phone apps do. While an agent that took over the
//! chat waits for a prompt to receive the conversation, or after the person
//! stopped a turn, perhaps by a stray click, a chip offers to continue.

use crate::chat::rich::Fence;
use crate::i18n::fl;
use sheprd_chat_protocol::{
    Author, EntryId, EntryKind, Status, Transcript, TurnEnd,
    directive::{self, Directive},
    next_step::{Question, YES, collect, next_line},
};
use sheprd_remote_control::control::recommendations::{Hint, Recommendations};
use sheprd_remote_control::control::shortcuts::TextShortcuts;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) dismissed: Option<EntryId>,
    pub(crate) hidden_hints: Vec<String>,
    pub(super) draft: Option<Draft>,
}

/// Only an unchanged draft assembled from this reply keeps the other chips open.
pub(super) struct Draft {
    pub(super) entry: EntryId,
    pub(super) text: String,
    picked: Vec<String>,
    hints: Vec<String>,
}

impl State {
    /// Hide the answered offer before the submitted prompt reaches the transcript.
    pub(super) fn submitted(&mut self, text: &str) {
        if let Some(draft) = self.draft.take().filter(|draft| draft.text == text) {
            self.dismissed = Some(draft.entry);
            self.hidden_hints = draft.hints;
        }
    }
}

impl Draft {
    pub(super) fn remaining(&self, chip: &Chip) -> bool {
        !self.picked.contains(&chip.text)
    }

    pub(super) fn add(
        previous: Option<&Self>,
        entry: EntryId,
        chips: &[Chip],
        hints: Vec<String>,
    ) -> Self {
        let mut picked = previous
            .map(|draft| draft.picked.clone())
            .unwrap_or_default();
        for chip in chips {
            if !picked.contains(&chip.text) {
                picked.push(chip.text.clone());
            }
        }
        Self {
            entry,
            text: picked.join("\n"),
            picked,
            hints,
        }
    }
}

/// The suggestions a chat offers, main first, and the agent message they
/// came with, which dismissing them is remembered by.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Offer {
    /// The offer is the one chip to continue with, drawn over the send
    /// button rather than as the agent's suggestions.
    pub(crate) continues: bool,
    /// The reply suggests nothing and ends with a question, so the offer
    /// is the answer [`YES`], drawn with a thumbs-up and ahead of the live
    /// suggestions.
    pub(crate) asks: bool,
    pub(crate) entry: EntryId,
    pub(crate) steps: Vec<String>,
}

/// One suggestion as its chip shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Chip {
    /// What the chip says.
    pub(crate) label: String,
    /// What a click sends.
    pub(crate) text: String,
    /// The text shortcut it names, whose use a click counts.
    pub(crate) shortcut: Option<String>,
}

/// `steps` as chips: one in words as it is, one naming a text shortcut
/// (`::next shortcut:ID`) as that shortcut in `shortcuts`, its title shown
/// and its whole text sent, and left out when this app holds no such
/// shortcut.
pub(crate) fn chips(steps: Vec<String>, shortcuts: &TextShortcuts) -> Vec<Chip> {
    steps
        .into_iter()
        .filter_map(|step| {
            if sheprd_chat_protocol::shortcut_hint::shortcut_id(&step).is_none() {
                return Some(Chip {
                    label: step.clone(),
                    text: step,
                    shortcut: None,
                });
            }
            let shortcut = shortcuts.named_by(&step)?;
            Some(Chip {
                label: shortcut.label(),
                text: shortcut.text.clone(),
                shortcut: Some(shortcut.id.clone()),
            })
        })
        .collect()
}

/// The suggestions `text`'s `::next` lines outside code offer, main first.
pub(crate) fn steps(text: &str) -> Vec<String> {
    if !text.contains("::next") {
        return Vec::new();
    }
    let mut fence: Option<Fence<'_>> = None;
    collect(text.lines().filter_map(|line| {
        match &fence {
            Some(open) => {
                if open.closes(line) {
                    fence = None;
                }
                return None;
            }
            None => {
                fence = Fence::open(line);
                if fence.is_some() {
                    return None;
                }
                // Text beside a bubble's effect name may open a code fence;
                // the opening line itself is still prose.
                if let Some(Directive::Bubble(opening)) = directive::line(line)
                    && !opening.closed
                {
                    fence = Fence::open(opening.text);
                }
            }
        }
        next_line(line)
    }))
}

/// Whether `text`, an agent's reply, ends with a question ([`Question`]),
/// skipping code fences, including one opened beside a bubble's name.
pub(crate) fn asks(text: &str) -> bool {
    if !text.contains(['?', '\u{ff1f}']) {
        return false;
    }
    let mut fence: Option<Fence<'_>> = None;
    let mut question = Question::default();
    for line in text.lines() {
        if let Some(open) = &fence {
            if open.closes(line) {
                fence = None;
            }
            question.code();
            continue;
        }
        fence = Fence::open(line);
        if fence.is_none()
            && let Some(Directive::Bubble(opening)) = directive::line(line)
            && !opening.closed
        {
            fence = Fence::open(opening.text);
        }
        if fence.is_some() {
            question.code();
        } else {
            question.line(line);
        }
    }
    question.asks()
}

/// The suggestions `transcript` offers: the last agent message's, when
/// nothing was said after it, the turn is over with nothing waiting on the
/// person, and it is not the one `dismissed`. An agent that took over
/// and has not had a prompt since offers one to continue with, as it is
/// handed the conversation only with a prompt, and so does a turn the
/// person stopped, in case they did not mean to. A reply that suggests
/// nothing and ends with a question offers [`YES`].
#[cfg(test)]
pub(crate) fn offer(transcript: &Transcript, dismissed: Option<EntryId>) -> Option<Offer> {
    eligible(transcript, dismissed, false)
}

fn eligible(transcript: &Transcript, dismissed: Option<EntryId>, live: bool) -> Option<Offer> {
    if transcript.status != Status::Idle
        || transcript.turn.is_some()
        || transcript.read_only
        || !transcript.permissions.is_empty()
        || !transcript.queued.is_empty()
    {
        return None;
    }
    for entry in transcript.entries.iter().rev() {
        match &entry.kind {
            EntryKind::User { .. }
            | EntryKind::Image {
                author: Author::User,
                ..
            } => return None,
            EntryKind::Agent { text } => {
                let mut steps = if Some(entry.id) == dismissed {
                    Vec::new()
                } else {
                    steps(text)
                };
                let asks = steps.is_empty() && Some(entry.id) != dismissed && asks(text);
                if asks {
                    steps.push(YES.to_owned());
                }
                return (live || !steps.is_empty()).then_some(Offer {
                    continues: false,
                    asks,
                    entry: entry.id,
                    steps,
                });
            }
            // Only a handoff to the agent the chat runs now waits for it:
            // after switching back unprompted, an earlier one went to
            // another agent, and one with nothing in it has nothing to
            // continue.
            EntryKind::Handoff(handoff)
                if handoff.kept > 0 && handoff.to.display_name() == transcript.agent =>
            {
                return continuing(entry.id, dismissed);
            }
            EntryKind::Handoff(_) => return None,
            EntryKind::Turn(summary) if summary.end == TurnEnd::Cancelled => {
                return continuing(entry.id, dismissed);
            }
            _ => {}
        }
    }
    None
}

/// The one suggestion to carry on with, offered by `entry` unless it is the
/// one `dismissed`.
fn continuing(entry: EntryId, dismissed: Option<EntryId>) -> Option<Offer> {
    (Some(entry) != dismissed).then(|| Offer {
        continues: true,
        asks: false,
        entry,
        steps: vec![fl!("chat-next-continue")],
    })
}

pub(super) const COMMAND: &str = "suggestions";

/// A previous offer. "Sent" means the next prompt matched it verbatim,
/// whether it was typed or picked. Edited prompts cannot be inferred.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Suggestion {
    pub(crate) chip: Chip,
    pub(crate) sent: bool,
}

/// Take a snapshot on demand, never on each frame or search keystroke.
/// The latest occurrence wins, keeping each reply's original order.
pub(crate) fn history(transcript: &Transcript, shortcuts: &TextShortcuts) -> Vec<Suggestion> {
    const LIMIT: usize = 100;
    let mut rows = Vec::new();
    // A reply can span several agent entries. They all share the same
    // following prompt until the reverse scan reaches another user entry.
    let mut next_prompt = None;
    for entry in transcript.entries.iter().rev() {
        match &entry.kind {
            EntryKind::User { text, .. } => next_prompt = Some(text.as_str()),
            EntryKind::Image {
                author: Author::User,
                ..
            } => next_prompt = None,
            EntryKind::Agent { text } => {
                for chip in chips(steps(text), shortcuts) {
                    if rows.iter().any(|row: &Suggestion| row.chip == chip) {
                        continue;
                    }
                    let sent = next_prompt == Some(chip.text.as_str());
                    rows.push(Suggestion { chip, sent });
                    if rows.len() == LIMIT {
                        return rows;
                    }
                }
            }
            _ => {}
        }
    }
    rows
}

pub(super) fn matching<'a>(
    rows: &'a [Suggestion],
    query: &str,
) -> impl Iterator<Item = &'a Suggestion> {
    let query = query.trim().to_lowercase();
    rows.iter()
        .filter(move |row| query.is_empty() || row.chip.label.to_lowercase().contains(&query))
}

/// Keep dismissal of a live condition independent of the reply. A new
/// attempt or commit can offer the same action again.
pub(crate) fn current(
    transcript: &Transcript,
    dismissed: Option<EntryId>,
    hidden: &[String],
    live: &Recommendations,
    shortcuts: &TextShortcuts,
) -> Option<(Offer, Vec<Chip>)> {
    let offer = eligible(transcript, dismissed, !live.hints.is_empty())?;
    let agent = chips(offer.steps.clone(), shortcuts);
    if offer.continues {
        return Some((offer, agent));
    }
    // The answer to the reply's question comes first: the agent waits on it.
    let mut result = Vec::new();
    let mut agent = agent.into_iter();
    if offer.asks {
        result.extend(agent.next());
    }
    result.extend(live_chips(live, hidden, shortcuts));
    result.truncate(sheprd_chat_protocol::next_step::MAX_NEXT_STEPS);
    for chip in agent {
        if result.len() == sheprd_chat_protocol::next_step::MAX_NEXT_STEPS {
            break;
        }
        // i18n: data
        if live.passed && chip.label.eq_ignore_ascii_case("Fix CI") {
            continue;
        }
        if live.hints.iter().any(|hint| {
            hint.label.eq_ignore_ascii_case(&chip.label)
                || hint
                    .shortcut
                    .as_ref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&chip.label))
        }) {
            continue;
        }
        if !result.iter().any(|item| item.text == chip.text) {
            result.push(chip);
        }
    }
    (!result.is_empty()).then_some((offer, result))
}

fn live_chips(live: &Recommendations, hidden: &[String], shortcuts: &TextShortcuts) -> Vec<Chip> {
    live.hints
        .iter()
        .filter(|hint| !hidden.contains(&hint.key))
        .map(|hint| hint_chip(hint, shortcuts))
        .collect()
}

/// `hint` as its chip: a text shortcut it names shows its title and sends
/// its text.
pub(crate) fn hint_chip(hint: &Hint, shortcuts: &TextShortcuts) -> Chip {
    let shortcut = hint.shortcut.as_ref().and_then(|name| {
        shortcuts
            .visible()
            .find(|item| item.title.eq_ignore_ascii_case(name))
    });
    Chip {
        label: shortcut.map_or_else(|| hint.label.clone(), |item| item.label()),
        text: shortcut.map_or_else(|| hint.label.clone(), |item| item.text.clone()),
        shortcut: shortcut.map(|item| item.id.clone()),
    }
}

pub(crate) fn with_history(
    transcript: &Transcript,
    shortcuts: &TextShortcuts,
    live: &Recommendations,
) -> Vec<Suggestion> {
    let mut rows = history(transcript, shortcuts);
    for chip in live_chips(live, &[], shortcuts).into_iter().rev() {
        rows.retain(|row| row.chip != chip);
        rows.insert(0, Suggestion { chip, sent: false });
    }
    rows.truncate(100);
    rows
}

#[cfg(test)]
mod tests;
