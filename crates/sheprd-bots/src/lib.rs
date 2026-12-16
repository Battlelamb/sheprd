//! Stateful coordinator bots: home folders under `~/.config/sheprd/bots/<slug>/`,
//! `SOUL.md` & `MEMORY.md`, SQLite work items, suggestions, triggers, one-shot waits,
//! nightly dreaming, and proactive look-around.
//!
//! Shared by `sheprd-acp`, `sheprd-automate`, `sheprd-remote-control`, and `sheprd-gpui`.
//! No GPUI, no async runtime.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod dream;
mod error;
mod home;
pub mod look_around;
pub mod memory_lines;
mod model;
pub mod preamble;
mod schedule;
mod store;
#[cfg(test)]
mod tests;

pub use error::{Error, Result};
pub use home::{BotHome, MemorySnapshot, default_bots_root};
pub use model::{
    BackgroundRun, BackgroundRunKind, BotConfig, BotSlug, DreamConfig, DreamEvery, Item, ItemActor,
    ItemEvent, ItemLink, ItemLinkKind, ItemQuestion, ItemStatus, ItemUpdate, LookAroundConfig,
    MAX_QUESTION_CHARS, MAX_QUESTION_OPTIONS, NewItem, NewSuggestion, NewTrigger, NewWait, Origin,
    PendingDelivery, QUIET_MARKER, Suggestion, SuggestionState, Trigger, TriggerSchedule, Wait,
    WaitKind, WaitState, validate_topic_name,
};
pub use store::{DELIVERY_CLAIM_TTL_SECS, SCHEMA_VERSION, Store, SuggestionHistory};
