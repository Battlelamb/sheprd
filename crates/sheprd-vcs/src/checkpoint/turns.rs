//! Pair a daemon-observed turn with the live chat prompt in the same pane.
//! A skipped or coalesced start leaves no baseline, so no restore is offered.
use crate::checkpoint::{Checkout, Checkpoint, Checkpoints, KEEP, run, script};
use std::sync::{Arc, OnceLock};

/// The chat thread (or chat endpoint on older hosts) and prompt entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnKey {
    pub chat: u128,
    pub entry: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnLink {
    pub key: TurnKey,
    pub before: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Boundary {
    #[default]
    Other,
    Start(Arc<OnceLock<String>>),
    End(TurnLink),
}

pub(super) struct Active {
    pub(super) checkout: Checkout,
    pub before: Arc<OnceLock<String>>,
    prompt: Option<TurnKey>,
    ambiguous: bool,
}

impl Active {
    pub fn new(checkout: Checkout) -> Self {
        Self {
            checkout,
            before: Arc::default(),
            prompt: None,
            ambiguous: false,
        }
    }

    pub fn finish(self, checkout: &Checkout) -> Option<TurnLink> {
        if self.ambiguous || self.checkout != *checkout {
            return None;
        }
        Some(TurnLink {
            key: self.prompt?,
            before: self.before.get()?.clone(),
        })
    }
}

impl Checkpoints {
    /// An agent in any session can write the same files. Mark both turns
    /// permanently, even if one finishes or disconnects before the other.
    pub(super) fn suppress_overlaps(&mut self) {
        let mut occupied = std::collections::HashMap::<&Checkout, &mut bool>::new();
        for watch in self.watches.values_mut() {
            for active in watch.active.values_mut() {
                if let Some(other) = occupied.get_mut(&active.checkout) {
                    **other = true;
                    active.ambiguous = true;
                } else {
                    occupied.insert(&active.checkout, &mut active.ambiguous);
                }
            }
        }

        // Another endpoint can report ongoing work after we queue a finish
        // but before the worker samples the files. Keep the snapshot only.
        for job in self.lanes.values_mut().flat_map(|lane| &mut lane.queue) {
            if matches!(job.boundary, Boundary::End(_)) && occupied.contains_key(&job.checkout) {
                job.boundary = Boundary::Other;
            }
        }
    }

    /// The chat stream and the daemon may arrive in either order. Bind only
    /// while both agree the agent is working, never from a historical entry.
    pub fn bind_prompt(&mut self, endpoint: &str, pane: &str, prompt: TurnKey) {
        if let Some(active) = self
            .watches
            .get_mut(endpoint)
            .and_then(|watch| watch.active.get_mut(pane))
        {
            active.ambiguous |= active.prompt.is_some_and(|key| key != prompt);
            active.prompt = Some(prompt);
        }
    }

    /// Keep only the visible chat's checkout warm. Background reads must
    /// never jump ahead of captures or the user's restore.
    pub fn track(&mut self, checkout: Option<Checkout>) {
        if self.timeline.as_ref().map(|(current, _)| current) == checkout.as_ref() {
            return;
        }
        if let Some((old, _)) = self.timeline.take()
            && !self.view.as_ref().is_some_and(|view| view.checkout == old)
            && let Some(lane) = self.lanes.get_mut(&old.host)
        {
            lane.queue.retain(|job| {
                job.checkout != old || job.request != crate::checkpoint::Request::List
            });
        }
        let Some(checkout) = checkout else { return };
        let Some(lane) = self.lane(&checkout.host) else {
            return;
        };
        let job = crate::checkpoint::Job {
            checkout: checkout.clone(),
            request: crate::checkpoint::Request::List,
            boundary: Boundary::Other,
        };
        if !lane.queue.contains(&job) && lane.running.as_ref() != Some(&job) {
            if lane.queue.len() >= crate::checkpoint::QUEUE_LIMIT {
                return;
            }
            lane.queue.push_back(job);
        }
        self.timeline = Some((checkout, Vec::new()));
    }

    /// Statistics in a listing compare adjacent snapshots. Reject pruned,
    /// interleaved or foreign baselines instead of guessing a predecessor.
    pub fn linked_turns(
        &self,
        checkout: &Checkout,
        chat: u128,
    ) -> impl Iterator<Item = &Checkpoint> {
        self.timeline
            .as_ref()
            .filter(|(current, _)| current == checkout)
            .into_iter()
            .flat_map(move |(current, list)| linked(list, current, chat))
    }
}

pub(super) fn linked<'a>(
    list: &'a [Checkpoint],
    checkout: &'a Checkout,
    chat: u128,
) -> impl Iterator<Item = &'a Checkpoint> {
    list.windows(2).filter_map(move |pair| {
        let [after, before] = pair else { return None };
        let link = after.turn.as_ref()?;
        (link.key.chat == chat
            && link.before == before.id
            && after.diff.files > 0
            && after.branch.as_deref() == Some(checkout.branch.as_str())
            && before.branch == after.branch)
            .then_some(after)
    })
}

pub(super) fn parse_link(line: &str) -> Option<TurnLink> {
    let mut fields = line.strip_prefix("Sheprd-Turn: ")?.split(' ');
    let id = fields
        .next()
        .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let chat = u128::from_str_radix(id, 16).ok()?;
    let entry = fields.next()?.parse().ok()?;
    let before = fields.next().filter(|id| script::valid_id(id))?;
    fields.next().is_none().then(|| TurnLink {
        key: TurnKey { chat, entry },
        before: before.to_owned(),
    })
}

pub(super) fn capture(
    checkout: &Checkout,
    label: &str,
    stamp: &str,
    boundary: &Boundary,
) -> crate::Result<Option<String>> {
    let body = script::capture_at(checkout, label, stamp, KEEP, boundary);
    let output = run(checkout, &body)?;
    if let Boundary::Start(baseline) = boundary {
        if let Some(id) = output
            .trim()
            .strip_prefix("baseline ")
            .filter(|id| script::valid_id(id))
        {
            let _ = baseline.set(id.to_owned());
            return Ok(None);
        }
        let created = script::parse_capture(&output)?;
        if let Some(id) = &created {
            let _ = baseline.set(id.clone());
        }
        return Ok(created);
    }
    script::parse_capture(&output)
}

#[cfg(feature = "test-support")]
impl Checkpoints {
    /// Load the same records as the worker, without starting Git in a UI test.
    pub fn load_timeline_fixture(&mut self, checkout: Checkout, output: &str) -> crate::Result<()> {
        self.timeline = Some((checkout, script::parse_list(output)?));
        Ok(())
    }
}
