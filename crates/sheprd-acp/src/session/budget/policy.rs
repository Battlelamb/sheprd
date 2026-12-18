//! Cumulative caps, evaluated before dispatch. Only turn count is known in advance.
use serde::{Deserialize, Serialize};
use sheprd_chat_protocol::{CommandId, TurnEnd, TurnSummary, thread::ThreadId};
use std::collections::VecDeque;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Limits {
    turns: Option<u64>,
    tokens: Option<u64>,
    seconds: Option<u64>,
}

impl Limits {
    pub(super) fn parse(words: &[&str]) -> Option<Self> {
        if words.is_empty() {
            return None;
        }
        let mut caps = Self::default();
        for word in words {
            let (key, value) = word.split_once('=')?;
            let slot = match key {
                "turns" => &mut caps.turns,
                "tokens" => &mut caps.tokens,
                "seconds" => &mut caps.seconds,
                _ => return None,
            };
            let value = value.parse().ok()?;
            if value == 0 || slot.replace(value).is_some() {
                return None;
            }
        }
        Some(caps)
    }

    fn extend(&mut self, other: Self) -> bool {
        let mut next = *self;
        for (slot, new) in [
            (&mut next.turns, other.turns),
            (&mut next.tokens, other.tokens),
            (&mut next.seconds, other.seconds),
        ] {
            if let Some(n) = new {
                if slot.is_none_or(|old| old > n) {
                    return false;
                }
                *slot = Some(n);
            }
        }
        *self = next;
        true
    }
}

pub(super) enum Edit {
    Set(Limits),
    Extend(Limits),
    Pause,
    Resume,
    Off,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Usage {
    turns: u64,
    descendant_turns: u64,
    duration_ms: u64,
    reported_tokens: u64,
    estimated_tokens: u64,
    unknown_tokens: u64,
    interrupted: u64,
    pending: Vec<ThreadId>,
    estimated_usd_micros: u64,
    unknown_cost: u64,
    last_end: Option<TurnEnd>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Account {
    pub(super) thread: ThreadId,
    limits: Option<Limits>,
    paused: bool,
    usage: Usage,
    #[serde(default)]
    edits: VecDeque<CommandId>,
}

impl Account {
    pub(super) fn new(thread: ThreadId) -> Self {
        Self {
            thread,
            limits: None,
            paused: false,
            usage: Usage::default(),
            edits: VecDeque::new(),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.limits.is_some() || self.paused
    }

    pub(super) fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "thread": self.thread, "limits": self.limits,
            "paused": self.paused, "usage": self.usage
        })
    }

    pub(super) fn edit(&mut self, id: CommandId, edit: Edit) -> bool {
        // The receipt and mutation share the same locked, atomic ledger write.
        if self.edits.contains(&id) {
            return true;
        }
        match edit {
            Edit::Set(caps) => self.limits = Some(caps),
            Edit::Extend(caps) => {
                if !self.limits.as_mut().is_some_and(|old| old.extend(caps)) {
                    return false;
                }
            }
            Edit::Pause => self.paused = true,
            Edit::Resume => self.paused = false,
            Edit::Off => {
                self.limits = None;
                self.paused = false;
            }
        }
        // Leave room for all 64 active reservations in the 8 KiB ledger.
        self.edits.push_front(id);
        self.edits.truncate(64);
        true
    }

    pub(super) fn pending(&self) -> &[ThreadId] {
        &self.usage.pending
    }

    pub(super) fn reserve(&mut self, member: ThreadId) {
        let u = &mut self.usage;
        u.turns = u.turns.saturating_add(1);
        u.pending.push(member);
        if member != self.thread {
            u.descendant_turns = u.descendant_turns.saturating_add(1);
        }
    }

    pub(super) fn refund(&mut self, member: ThreadId) {
        let u = &mut self.usage;
        if let Some(i) = u.pending.iter().position(|id| *id == member) {
            u.pending.swap_remove(i);
            u.turns = u.turns.saturating_sub(1);
            if member != self.thread {
                u.descendant_turns = u.descendant_turns.saturating_sub(1);
            }
        }
    }

    pub(super) fn finish(
        &mut self,
        member: ThreadId,
        summary: Option<&TurnSummary>,
        usd: Option<u64>,
    ) {
        let u = &mut self.usage;
        let Some(i) = u.pending.iter().position(|id| *id == member) else {
            return;
        };
        u.pending.swap_remove(i);
        if let Some(delta) = usd {
            u.estimated_usd_micros = u.estimated_usd_micros.saturating_add(delta);
        } else {
            u.unknown_cost = u.unknown_cost.saturating_add(1);
        }
        u.last_end = summary.map(|s| s.end);
        if let Some(s) = summary {
            u.duration_ms = u.duration_ms.saturating_add(s.duration_ms);
        } else {
            u.interrupted = u.interrupted.saturating_add(1);
        }
        if let Some(t) = summary.and_then(|s| s.tokens) {
            if t.total > 0 {
                u.reported_tokens = u.reported_tokens.saturating_add(t.total);
                return;
            }
            // As in automation budgets, include cached reads. Thought tokens
            // may be a subset of output. No independent write count in ACP.
            let estimate = sheprd_automation::report::Tokens {
                input: t.input,
                output: t.output,
                cache_read: t.cached,
                cache_write: 0,
            }
            .total();
            if estimate > 0 {
                u.estimated_tokens = u.estimated_tokens.saturating_add(estimate);
                return;
            }
        }
        u.unknown_tokens = u.unknown_tokens.saturating_add(1);
    }

    pub(super) fn report(&self, policy: &impl BudgetPolicy) -> String {
        let state = match policy.pause_reason(self) {
            Some(why) => format!("paused ({why}). Use /budget extend, set, resume or off"),
            None if self.enabled() => "active".into(),
            None => "off. Use /budget set turns=5 tokens=50000 seconds=600".into(),
        };
        let limit = |v: Option<u64>| v.map_or_else(|| "unlimited".into(), |v| v.to_string());
        let l = self.limits.unwrap_or_default();
        let u = &self.usage;
        format!(
            "Task budget {state}\nThread {} · {} turns / {} ({} delegated) · {} ms / {} seconds · {} pending or unconfirmed · {} interrupted\nTokens: {} reported + {} estimated / {} · {} turns unknown. Cost: {} estimated micro-USD · {} turns unknown.",
            self.thread,
            u.turns,
            limit(l.turns),
            u.descendant_turns,
            u.duration_ms,
            limit(l.seconds),
            u.pending.len(),
            u.interrupted,
            u.reported_tokens,
            u.estimated_tokens,
            limit(l.tokens),
            u.unknown_tokens,
            u.estimated_usd_micros,
            u.unknown_cost
        )
    }
}

/// A replacement policy can make different decisions about partial telemetry
/// without changing reservation, persistence or delivery.
pub(super) trait BudgetPolicy {
    fn pause_reason(&self, account: &Account) -> Option<&'static str>;
}

pub(super) struct Caps;
impl BudgetPolicy for Caps {
    fn pause_reason(&self, account: &Account) -> Option<&'static str> {
        if account.paused {
            return Some("manual pause");
        }
        let caps = account.limits?;
        let u = &account.usage;
        if caps.turns.is_some_and(|n| u.turns >= n) {
            return Some("turn limit");
        }
        if let Some(limit) = caps.tokens {
            if u.unknown_tokens > 0 {
                return Some("token usage unknown, choose limits without tokens");
            }
            if u.reported_tokens.saturating_add(u.estimated_tokens) >= limit {
                return Some("token limit");
            }
        }
        if let Some(limit) = caps.seconds {
            if u.interrupted > 0 {
                return Some("duration unknown, choose limits without seconds");
            }
            if u.duration_ms / 1000 >= limit {
                return Some("time limit");
            }
        }
        None
    }
}
