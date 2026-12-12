//! Luau components an agent draws in a message: a `sheprd-luau` fence
//! holding a mod's main chunk, `sheprd.mod { init, update, view }`, run in
//! the mods' sandbox on a worker thread and drawn with the mods' elements.
//! A control's message goes to the component's `update`, and `sheprd.send`
//! puts a result in the chat's message box for the person to send.
//!
//! The component is the agent's, so it is untrusted: it sees no app state,
//! cannot run the app's commands, and runs under tighter CPU, memory, node,
//! and timer budgets than user-installed mods. Only what it draws and sends
//! leaves its thread, as checked data.

mod worker;

use sheprd_chat_protocol::EntryId;
use sheprd_mods::{Data, Node};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
};
use worker::{Job, Outcome, Run};

/// The fence that holds a component.
pub(crate) const FENCE: &str = sheprd_chat_protocol::component::FENCE;
/// Bytes of a component's source; a longer fence stays code.
pub(crate) const MAX_SOURCE: usize = sheprd_chat_protocol::component::MAX_SOURCE;
/// Bytes of a result's data, as JSON, that reach the message box, as for a
/// page's `sheprd.send`; larger data is left out.
const MAX_DATA: usize = 8 * 1024;
/// Components one chat keeps; showing another forgets the first.
const MAX_SLOTS: usize = 32;

/// Where a component shows in its chat: the message and its part.
pub(crate) type Key = (EntryId, usize);

/// A component at the worker: its chat's number and where it shows there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Owner {
    chat: u64,
    key: Key,
}

/// What a component shows now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shown {
    /// Loading, before its first view.
    Starting,
    /// Its last view; `None` when it drew nothing.
    Drawn(Option<Node>),
    /// Its source, `update`, or `view` failed.
    Failed(String),
    /// Unloaded to make room for others; it runs again from the start when
    /// asked.
    Paused,
}

struct Slot {
    source: Arc<str>,
    shown: Shown,
    /// Its latest load; outcomes of earlier ones are stale.
    run: u64,
    /// Messages sent to that load, and how many it heard before it drew
    /// what shows.
    sent: u64,
    heard: u64,
}

/// One chat's components.
pub(crate) struct Components {
    chat: u64,
    /// Drawing asks for a component, so it may load one.
    slots: RefCell<BTreeMap<Key, Slot>>,
    /// Loads started, which numbers the next.
    runs: Cell<u64>,
    reply: Sender<Outcome>,
    outcomes: Receiver<Outcome>,
}

impl Default for Components {
    fn default() -> Self {
        static CHATS: AtomicU64 = AtomicU64::new(0);
        let (reply, outcomes) = mpsc::channel();
        Self {
            chat: CHATS.fetch_add(1, Ordering::Relaxed),
            slots: RefCell::default(),
            runs: Cell::new(0),
            reply,
            outcomes,
        }
    }
}

impl Drop for Components {
    fn drop(&mut self) {
        let _ = worker::jobs().send(Job::Forget { chat: self.chat });
    }
}

impl Components {
    /// What the component at `key` shows, loading `source` there first when
    /// it is new to the chat or replaces what was there.
    pub(crate) fn show(&self, key: Key, source: &Arc<str>) -> Shown {
        let mut slots = self.slots.borrow_mut();
        if let Some(slot) = slots.get(&key)
            && slot.source == *source
        {
            return slot.shown.clone();
        }
        if !slots.contains_key(&key)
            && slots.len() >= MAX_SLOTS
            && let Some((first, _)) = slots.pop_first()
        {
            self.drop_at(first);
        }
        let run = self.load(key, source);
        slots.insert(
            key,
            Slot {
                source: source.clone(),
                shown: Shown::Starting,
                run,
                sent: 0,
                heard: 0,
            },
        );
        Shown::Starting
    }

    /// Runs the component at `key` again from the start, as after a pause
    /// or an error.
    pub(crate) fn restart(&self, key: Key) {
        let mut slots = self.slots.borrow_mut();
        let Some(slot) = slots.get_mut(&key) else {
            return;
        };
        slot.shown = Shown::Starting;
        slot.run = self.load(key, &slot.source);
        (slot.sent, slot.heard) = (0, 0);
    }

    /// Hands a control's message to the component at `key`.
    pub(crate) fn send(&self, key: Key, msg: Data) {
        let owner = Owner {
            chat: self.chat,
            key,
        };
        if let Some(slot) = self.slots.borrow_mut().get_mut(&key) {
            slot.sent += 1;
        }
        let _ = worker::jobs().send(Job::Message { owner, msg });
    }

    /// Whether what shows at `key` was drawn after its latest message.
    pub(crate) fn answered(&self, key: Key) -> bool {
        let slots = self.slots.borrow();
        slots.get(&key).is_some_and(|slot| slot.heard >= slot.sent)
    }

    /// Starts a load of `source` at `key` and returns its number.
    fn load(&self, key: Key, source: &Arc<str>) -> u64 {
        let run = self.runs.get() + 1;
        self.runs.set(run);
        let _ = worker::jobs().send(Job::Load {
            owner: Owner {
                chat: self.chat,
                key,
            },
            run,
            source: source.clone(),
            reply: self.reply.clone(),
        });
        run
    }

    /// Applies what the components did since the last poll: the messages
    /// whose components drew anew or answered, and the results they sent, as text for
    /// the chat's message box.
    pub(crate) fn poll(&mut self) -> (Vec<EntryId>, Vec<String>) {
        let mut drawn = Vec::new();
        let mut sent = Vec::new();
        let slots = self.slots.get_mut();
        for outcome in self.outcomes.try_iter() {
            let current = |(key, run): Run| slots.get(&key).is_some_and(|slot| slot.run == run);
            let ((key, _), heard, shown) = match outcome {
                Outcome::Drawn { run, .. } | Outcome::Paused(run) if !current(run) => continue,
                Outcome::Drawn { run, heard, tree } => {
                    (run, heard, tree.map_or_else(Shown::Failed, Shown::Drawn))
                }
                Outcome::Paused(run) => (run, 0, Shown::Paused),
                Outcome::Sent { run, summary, data } => {
                    if current(run) {
                        sent.push(sent_text(&summary, &data));
                    }
                    continue;
                }
            };
            if let Some(slot) = slots.get_mut(&key)
                && (slot.shown != shown || slot.heard < heard)
            {
                slot.shown = shown;
                slot.heard = heard;
                if !drawn.contains(&key.0) {
                    drawn.push(key.0);
                }
            }
        }
        (drawn, sent)
    }

    /// Keeps only the components `shows` says the chat still draws with
    /// their source.
    pub(crate) fn retain(&mut self, shows: impl Fn(Key, &str) -> bool) {
        let mut gone = Vec::new();
        self.slots.get_mut().retain(|key, slot| {
            let keep = shows(*key, &slot.source);
            if !keep {
                gone.push(*key);
            }
            keep
        });
        for key in gone {
            self.drop_at(key);
        }
    }

    /// Stops the component the chat no longer shows at `key`, timers and
    /// all, freeing its place at the worker.
    fn drop_at(&self, key: Key) {
        let owner = Owner {
            chat: self.chat,
            key,
        };
        let _ = worker::jobs().send(Job::Drop { owner });
    }

    pub(crate) fn clear(&mut self) {
        self.slots.get_mut().clear();
        let _ = worker::jobs().send(Job::Forget { chat: self.chat });
    }
}

/// The message-box text for a result a component sent: written for the
/// agent, in English like its other prompts, with the summary on one line
/// and the data as JSON.
fn sent_text(summary: &str, data: &Data) -> String {
    let summary = crate::truncate::one_line(summary, sheprd_mods::MAX_SUMMARY);
    let mut text = if summary.is_empty() {
        // i18n: data
        "The component sent a result".to_owned()
    } else {
        // i18n: data
        format!("The component sent a result: \"{summary}\"")
    };
    if *data != Data::Nil {
        let json: String = json(data)
            .to_string()
            .chars()
            .filter(|c| !crate::notifications::unsafe_char(*c))
            .collect();
        if json.len() > MAX_DATA {
            // i18n: data
            text.push_str("\n(Its data, over 8 KB as JSON, was left out.)");
            return text;
        }
        let longest = json.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        text.push_str(&format!("\n{fence}json\n{json}\n{fence}"));
    }
    text
}

fn json(data: &Data) -> serde_json::Value {
    use serde_json::Value;
    match data {
        Data::Nil => Value::Null,
        Data::Bool(value) => Value::Bool(*value),
        Data::Integer(value) => Value::from(*value),
        Data::Number(value) => {
            serde_json::Number::from_f64(*value).map_or(Value::Null, Value::Number)
        }
        Data::String(value) => Value::String(value.clone()),
        Data::List(items) => Value::Array(items.iter().map(json).collect()),
        Data::Map(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), json(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
