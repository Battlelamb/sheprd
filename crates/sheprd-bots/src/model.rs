//! Shared domain types for coordinator bots.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use uuid::Uuid;

/// Output marker indicating a background bot turn has nothing to report.
pub const QUIET_MARKER: &str = "__SHEPRD_QUIET__";

/// Maximum length of a `Needs you` question line.
pub const MAX_QUESTION_CHARS: usize = 140;

/// Maximum quick-reply options on a `Needs you` card.
pub const MAX_QUESTION_OPTIONS: usize = 6;

/// Validated lowercase folder slug under `~/.config/sheprd/bots/<slug>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BotSlug(String);

impl BotSlug {
    /// Validate and construct a slug (`[a-z0-9][a-z0-9-]{0,39}`).
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 40 {
            return Err(Error::InvalidSlug(raw.to_owned()));
        }
        let mut chars = trimmed.chars();
        let first = chars
            .next()
            .ok_or_else(|| Error::InvalidSlug(raw.to_owned()))?;
        if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
            return Err(Error::InvalidSlug(raw.to_owned()));
        }
        if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err(Error::InvalidSlug(raw.to_owned()));
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Derive a valid slug from a display name, falling back to `"bot"`.
    pub fn from_name(name: &str) -> Self {
        let mut out = String::new();
        let mut prev_dash = false;
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() {
                out.push(ch.to_ascii_lowercase());
                prev_dash = false;
            } else if !out.is_empty() && !prev_dash {
                out.push('-');
                prev_dash = true;
            }
            if out.len() >= 40 {
                break;
            }
        }
        while out.ends_with('-') {
            out.pop();
        }
        Self::parse(&out).unwrap_or_else(|_| Self("bot".to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BotSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for BotSlug {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BotSlug {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        Self::parse(&value)
    }
}

impl From<BotSlug> for String {
    fn from(value: BotSlug) -> Self {
        value.0
    }
}

impl FromStr for BotSlug {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// Validate a topic filename stem under `memory/<topic>.md`.
pub fn validate_topic_name(raw: &str) -> Result<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 40 || trimmed == "archive" {
        return Err(Error::InvalidTopic(raw.to_owned()));
    }
    let mut chars = trimmed.chars();
    let first = chars
        .next()
        .ok_or_else(|| Error::InvalidTopic(raw.to_owned()))?;
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return Err(Error::InvalidTopic(raw.to_owned()));
    }
    if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return Err(Error::InvalidTopic(raw.to_owned()));
    }
    Ok(trimmed)
}

/// How often nightly memory dreaming runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamEvery {
    #[default]
    Night,
    Week,
}

/// Configuration for nightly memory dreaming.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DreamConfig {
    pub enabled: bool,
    /// Local wall-clock time `HH:MM`, default `"03:00"`.
    pub at: String,
    pub every: DreamEvery,
    /// Include redacted owner prompts from `observed_repos` in `sheprd-traces`.
    pub include_observed_repos: bool,
    /// Unix epoch seconds of the last successful dream run.
    pub last_run_at: Option<i64>,
    /// Unix epoch seconds through which transcripts/traces were processed.
    pub last_through_at: Option<i64>,
}

impl Default for DreamConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            at: "03:00".to_owned(),
            every: DreamEvery::Night,
            include_observed_repos: true,
            last_run_at: None,
            last_through_at: None,
        }
    }
}

/// Configuration for periodic read-only proactive look-around.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookAroundConfig {
    pub enabled: bool,
    pub every_hours: u8,
    pub start_hour: u8,
    pub end_hour: u8,
    pub weekdays_only: bool,
    pub focus: String,
    pub last_run_at: Option<i64>,
}

impl Default for LookAroundConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            every_hours: 4,
            start_hour: 8,
            end_hour: 20,
            weekdays_only: true,
            focus: String::new(),
            last_run_at: None,
        }
    }
}

/// On-disk `bot.toml` manifest inside `~/.config/sheprd/bots/<slug>/`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConfig {
    pub slug: BotSlug,
    pub name: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub observed_repos: Vec<String>,
    #[serde(default)]
    pub home_thread_id: Option<Uuid>,
    #[serde(default)]
    pub home_session_id: Option<String>,
    #[serde(default)]
    pub home_endpoint_id: Option<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub dream: DreamConfig,
    #[serde(default)]
    pub look_around: LookAroundConfig,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

impl BotConfig {
    pub fn new(slug: BotSlug, name: impl Into<String>, now: i64) -> Self {
        Self {
            slug,
            name: name.into(),
            agent: "claude".to_owned(),
            model: String::new(),
            observed_repos: Vec::new(),
            home_thread_id: None,
            home_session_id: None,
            home_endpoint_id: None,
            paused: false,
            dream: DreamConfig::default(),
            look_around: LookAroundConfig::default(),
            created_at: now,
            updated_at: now,
        }
    }
}

/// Where an item or bot conversation originated (clean seam for future Moltis channels).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    #[default]
    Desktop,
    Mobile,
    External {
        channel: String,
        account: String,
        thread: String,
    },
}

/// Lifecycle state of a tracked bot work item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    #[default]
    Planned,
    Working,
    Waiting,
    NeedsYou,
    Done,
    Canceled,
}

impl ItemStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::NeedsYou => "needs_you",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }

    pub const fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }
}

impl FromStr for ItemStatus {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "planned" => Ok(Self::Planned),
            "working" => Ok(Self::Working),
            "waiting" => Ok(Self::Waiting),
            "needs_you" | "needs-you" => Ok(Self::NeedsYou),
            "done" => Ok(Self::Done),
            "canceled" | "cancelled" => Ok(Self::Canceled),
            other => Err(Error::InvalidInput(format!("unknown item status: {other}"))),
        }
    }
}

/// Structured decision prompt attached to a `NeedsYou` item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemQuestion {
    pub ask: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub recommended: Option<usize>,
}

impl ItemQuestion {
    pub fn validate(&self) -> Result<()> {
        let trimmed = self.ask.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_QUESTION_CHARS {
            return Err(Error::InvalidInput(format!(
                "question must be 1..={MAX_QUESTION_CHARS} characters"
            )));
        }
        if self.options.len() > MAX_QUESTION_OPTIONS {
            return Err(Error::InvalidInput(format!(
                "at most {MAX_QUESTION_OPTIONS} options allowed"
            )));
        }
        if let Some(rec) = self.recommended
            && rec >= self.options.len()
        {
            return Err(Error::InvalidInput(
                "recommended option index out of range".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Kind of link attached to an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemLinkKind {
    Worker,
    Pr,
    Url,
    File,
    Wait,
    Automation,
    Thread,
}

impl ItemLinkKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Pr => "pr",
            Self::Url => "url",
            Self::File => "file",
            Self::Wait => "wait",
            Self::Automation => "automation",
            Self::Thread => "thread",
        }
    }
}

impl FromStr for ItemLinkKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "worker" => Ok(Self::Worker),
            "pr" => Ok(Self::Pr),
            "url" => Ok(Self::Url),
            "file" => Ok(Self::File),
            "wait" => Ok(Self::Wait),
            "automation" => Ok(Self::Automation),
            "thread" => Ok(Self::Thread),
            other => Err(Error::InvalidInput(format!("unknown link kind: {other}"))),
        }
    }
}

/// Link between an item and an external resource or worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemLink {
    pub kind: ItemLinkKind,
    pub target: String,
    pub created_at: i64,
}

/// Actor who recorded an item event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemActor {
    Owner,
    Bot,
    System,
}

/// Chronological event on an item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemEvent {
    pub id: i64,
    pub item_number: i64,
    pub actor: ItemActor,
    pub kind: String,
    pub body: String,
    pub created_at: i64,
}

/// A tracked work item owned by a coordinator bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub number: i64,
    pub title: String,
    pub description: String,
    pub done_means: String,
    pub status: ItemStatus,
    pub origin: Origin,
    pub thread_id: Option<Uuid>,
    pub question: Option<ItemQuestion>,
    pub wait_note: Option<String>,
    pub close_note: Option<String>,
    pub snoozed_until: Option<i64>,
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub closed_at: Option<i64>,
    #[serde(default)]
    pub links: Vec<ItemLink>,
}

/// Parameters for creating a new work item.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NewItem {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub done_means: String,
    #[serde(default)]
    pub status: ItemStatus,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default)]
    pub thread_id: Option<Uuid>,
}

/// Parameters for updating an existing item's state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ItemUpdate {
    pub status: Option<ItemStatus>,
    pub comment: Option<String>,
    pub question: Option<ItemQuestion>,
    pub wait_note: Option<String>,
    pub close_note: Option<String>,
    pub snoozed_until: Option<Option<i64>>,
    pub expected_version: Option<i64>,
}

/// State of a proactive Look-around suggestion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionState {
    #[default]
    Open,
    Accepted,
    Dismissed,
}

impl SuggestionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Accepted => "accepted",
            Self::Dismissed => "dismissed",
        }
    }
}

impl FromStr for SuggestionState {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "open" => Ok(Self::Open),
            "accepted" => Ok(Self::Accepted),
            "dismissed" => Ok(Self::Dismissed),
            other => Err(Error::InvalidInput(format!(
                "unknown suggestion state: {other}"
            ))),
        }
    }
}

/// Proactive suggestion produced by Look-around.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: Uuid,
    pub title: String,
    pub why: String,
    pub ask: String,
    pub link: Option<String>,
    pub state: SuggestionState,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Input to create a new suggestion.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewSuggestion {
    pub title: String,
    pub why: String,
    pub ask: String,
    #[serde(default)]
    pub link: Option<String>,
}

/// Recurring schedule expression for a bot trigger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerSchedule {
    At {
        time: String,
        #[serde(default)]
        days: Option<String>,
        #[serde(default)]
        tz: Option<String>,
    },
    Every {
        interval: String,
    },
    Cron {
        expr: String,
        #[serde(default)]
        tz: Option<String>,
    },
}

impl TriggerSchedule {
    /// Validate that every schedule field can be compiled and executed by `sheprd-automate`.
    pub fn validate(&self) -> Result<()> {
        crate::schedule::validate_schedule(self)
    }
}

/// A durable owner-answer or wakeup prompt queued for delivery to the bot's chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDelivery {
    pub id: i64,
    pub item_number: Option<i64>,
    pub kind: String,
    pub prompt: String,
    pub created_at: i64,
    pub delivered_at: Option<i64>,
}

/// Recurring conversational trigger managed by a bot and executed by `sheprd-automate`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trigger {
    pub id: Uuid,
    pub name: String,
    pub schedule: TriggerSchedule,
    pub prompt: String,
    pub precheck: Option<String>,
    pub thread_id: Option<Uuid>,
    pub enabled: bool,
    pub last_run_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Input to create a recurring bot trigger.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewTrigger {
    pub name: String,
    pub schedule: TriggerSchedule,
    pub prompt: String,
    #[serde(default)]
    pub precheck: Option<String>,
    #[serde(default)]
    pub thread_id: Option<Uuid>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

const fn default_true() -> bool {
    true
}

/// Condition for a one-shot bot wait.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaitKind {
    /// Wake once when PR checks finish, conflict appears, review lands, PR merges/closes, or deadline hits.
    Pr { repo: String, number: u64 },
    /// Wake once at `fire_at` (Unix epoch seconds).
    At { fire_at: i64 },
}

/// Lifecycle of a one-shot wait.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitState {
    #[default]
    Active,
    Fired,
    Canceled,
}

impl WaitState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Fired => "fired",
            Self::Canceled => "canceled",
        }
    }
}

impl FromStr for WaitState {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "active" => Ok(Self::Active),
            "fired" => Ok(Self::Fired),
            "canceled" => Ok(Self::Canceled),
            other => Err(Error::InvalidInput(format!("unknown wait state: {other}"))),
        }
    }
}

/// A one-shot wait registered by a bot and watched by `sheprd-automate`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    pub id: Uuid,
    pub name: String,
    pub kind: WaitKind,
    pub prompt: String,
    pub item_number: Option<i64>,
    pub thread_id: Option<Uuid>,
    pub deadline_at: Option<i64>,
    pub baseline_json: Option<String>,
    pub state: WaitState,
    pub created_at: i64,
    pub fired_at: Option<i64>,
}

/// Input to create a one-shot wait.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewWait {
    pub name: String,
    pub kind: WaitKind,
    pub prompt: String,
    #[serde(default)]
    pub item_number: Option<i64>,
    #[serde(default)]
    pub thread_id: Option<Uuid>,
    #[serde(default)]
    pub deadline_at: Option<i64>,
}

/// Kind of background bot run recorded in history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundRunKind {
    Dream,
    LookAround,
    Trigger,
    Wait,
}

impl BackgroundRunKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dream => "dream",
            Self::LookAround => "look_around",
            Self::Trigger => "trigger",
            Self::Wait => "wait",
        }
    }
}

impl FromStr for BackgroundRunKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "dream" => Ok(Self::Dream),
            "look_around" => Ok(Self::LookAround),
            "trigger" => Ok(Self::Trigger),
            "wait" => Ok(Self::Wait),
            other => Err(Error::InvalidInput(format!(
                "unknown background run kind: {other}"
            ))),
        }
    }
}

/// Recorded execution of a dream, look-around, trigger, or wait.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundRun {
    pub id: i64,
    pub kind: BackgroundRunKind,
    pub ref_id: Option<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub ok: bool,
    pub summary: String,
}
