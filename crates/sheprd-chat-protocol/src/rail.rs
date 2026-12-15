//! Agent-authored panels in the ACP chat right sidebar.
//!
//! Panels are declarative, theme-tokenized, strictly bounded data — never code,
//! HTML, CSS, or arbitrary commands. Interactive controls keep local UI state,
//! and action buttons either draft/send a chat prompt, copy text, open an
//! `https://` URL, or merge a GitHub pull request, on explicit user click. A
//! button may name conditions ([`RailWhen`]) the client checks live, showing
//! it only while one holds.

use serde::{Deserialize, Serialize};

/// Built-in live coordination panel. Each group uses its pod UUID and
/// lists the reporting chat first. Consumers resolve navigation only from
/// the attached pane, never from a rail item or an action supplied by a peer.
pub const POD_PANEL: &str = "sheprd-pod-activity";

/// Maximum agent-authored panels kept per chat transcript.
pub const MAX_RAIL_PANELS: usize = 8;
/// Maximum worktree-scoped panels shared across chats in one worktree.
pub const MAX_WORKTREE_RAIL_PANELS: usize = 8;
/// Maximum top-level components in one panel body.
pub const MAX_PANEL_COMPONENTS: usize = 48;
/// Maximum items in a checklist, list, stat strip, kv table, group, or table rows.
pub const MAX_PANEL_ITEMS: usize = 48;
/// Maximum serialized JSON bytes accepted for one panel.
pub const MAX_PANEL_BYTES: usize = 32 * 1024;
/// Maximum bytes for an identifier (`id`).
pub const MAX_ID_BYTES: usize = 64;
/// Maximum bytes for short labels, titles, keys, or badge text.
pub const MAX_LABEL_BYTES: usize = 160;
/// Maximum bytes for longer body text, subtitles, or URLs.
pub const MAX_TEXT_BYTES: usize = 1024;
/// Maximum bytes for an action prompt.
pub const MAX_ACTION_PROMPT_BYTES: usize = 4096;
/// Maximum columns in a compact rail table.
pub const MAX_TABLE_COLUMNS: usize = 4;
/// Maximum buttons in an action row.
pub const MAX_ACTIONS: usize = 4;
/// Maximum conditions on one button.
pub const MAX_CONDITIONS: usize = 4;
/// Maximum options in a segmented choice control.
pub const MAX_CHOICES: usize = 6;
/// Maximum segments in a segmented progress bar or score bar.
pub const MAX_SEGMENTS: usize = 10;

/// Why a [`RailPanel`] was rejected.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RailError {
    #[error("panel id `{0}` must be 1..={MAX_ID_BYTES} ASCII letters, digits, `-`, or `_`")]
    InvalidId(String),
    #[error("panel title must be non-empty and at most {MAX_LABEL_BYTES} bytes")]
    InvalidTitle,
    #[error("panel exceeds the {MAX_PANEL_BYTES}-byte limit")]
    TooLarge,
    #[error("panel has more than {MAX_PANEL_COMPONENTS} components")]
    TooManyComponents,
    #[error("component field `{0}` is empty, too long, or holds unsafe control characters")]
    InvalidText(&'static str),
    #[error("component `{0}` exceeds its item, column, or bound limit")]
    Bounds(&'static str),
    #[error("URL must start with https:// and be at most {MAX_TEXT_BYTES} bytes")]
    InvalidUrl,
    #[error("pull request must be https://github.com/OWNER/REPO/pull/N")]
    InvalidPullRequest,
    #[error("only a button can merge a pull request")]
    MergeOutsideButton,
}

/// Semantic theme role for text, badges, progress fills, and callouts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailTone {
    #[default]
    Normal,
    Muted,
    Accent,
    Success,
    Warning,
    Danger,
    Purple,
}

/// A compact tinted pill badge.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailBadge {
    pub text: String,
    #[serde(default)]
    pub tone: RailTone,
}

/// One segment of a multi-segment progress bar.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailSegment {
    pub label: String,
    pub value: u64,
    #[serde(default)]
    pub tone: RailTone,
}

/// Determinate, segmented, or indeterminate progress bar.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailProgress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<u64>,
    #[serde(default = "default_max")]
    pub max: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default)]
    pub tone: RailTone,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<RailSegment>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub indeterminate: bool,
}

fn default_max() -> u64 {
    100
}

fn default_score_max() -> u8 {
    5
}

fn default_grid_cols() -> u8 {
    2
}

/// One compact counter pill in a [`RailComponent::StatStrip`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailStat {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub label: String,
    #[serde(default)]
    pub tone: RailTone,
}

/// One checkbox item in a checklist or nested group.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailCheckItem {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub checked: bool,
    /// Whether the user can toggle this checkbox locally in the sidebar.
    #[serde(default)]
    pub interactive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<RailBadge>,
}

/// Safe user-triggered action attached to a list row or button.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RailAction {
    /// Puts `prompt` into the chat composer without sending it.
    Draft { prompt: String },
    /// Sends `prompt` as the user's next turn. A button's click shows the
    /// whole prompt, and it goes only once the user confirms it; a list row
    /// drafts it into the composer instead. Agent text is never sent unseen.
    Send { prompt: String },
    /// Opens an `https://` URL in the user's browser.
    OpenUrl { url: String },
    /// Copies `text` to the clipboard.
    Copy { text: String },
    /// Merges the GitHub pull request at `url` (protocol revision 15). Only a
    /// button carries it; clients ask the user to confirm, and merge only a
    /// pull request they see open, green, and free of conflicts.
    MergePullRequest { url: String },
}

/// A state of a GitHub pull request, or of its review, that a client checks
/// live (protocol revision 15): a button naming some shows while any holds,
/// even after the agent stopped, and hides while none does or the client
/// cannot tell.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RailWhen {
    /// Open, not a draft, every check passed, and GitHub can merge it cleanly.
    PrReady { url: String },
    /// Its branch conflicts with its base.
    PrConflicts { url: String },
    /// A check failed.
    ChecksFailed { url: String },
    /// Greptile's confidence in it is below `score`, of 5.
    GreptileBelow { url: String, score: u8 },
}

impl RailWhen {
    /// The pull request the condition is about.
    pub fn url(&self) -> &str {
        match self {
            Self::PrReady { url }
            | Self::PrConflicts { url }
            | Self::ChecksFailed { url }
            | Self::GreptileBelow { url, .. } => url,
        }
    }
}

/// One scannable row in a [`RailComponent::List`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailListItem {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub dot: RailTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Optional 0..=100 inline horizontal sparkbar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spark: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<RailBadge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<RailAction>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mono: bool,
}

/// One compact KPI metric tile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailMetric {
    pub label: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    #[serde(default)]
    pub tone: RailTone,
}

/// One aligned key–value metadata row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailKvRow {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mono: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<RailBadge>,
}

/// One button inside a [`RailComponent::Actions`] row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailButton {
    pub label: String,
    #[serde(default)]
    pub tone: RailTone,
    pub action: RailAction,
    /// Shown only while one of these holds; always shown when empty
    /// (protocol revision 15).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<RailWhen>,
}

impl RailButton {
    /// Whether the button needs protocol revision 15 to be read.
    pub fn is_live(&self) -> bool {
        !self.when.is_empty() || matches!(self.action, RailAction::MergePullRequest { .. })
    }
}

/// One cell in a compact [`RailComponent::Table`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RailCell {
    Text(String),
    Badge(RailBadge),
}

/// One line in a bounded [`RailComponent::Log`] tail.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailLogLine {
    pub text: String,
    #[serde(default)]
    pub tone: RailTone,
}

/// Declarative components rendered inside an agent-authored rail panel.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RailComponent {
    Text {
        text: String,
        #[serde(default)]
        tone: RailTone,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bold: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mono: bool,
    },
    Progress(RailProgress),
    Score {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        value: u8,
        #[serde(default = "default_score_max")]
        max: u8,
        #[serde(default)]
        tone: RailTone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
    },
    StatStrip {
        items: Vec<RailStat>,
    },
    Checklist {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        items: Vec<RailCheckItem>,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        items: Vec<RailListItem>,
    },
    Grid {
        #[serde(default = "default_grid_cols")]
        cols: u8,
        items: Vec<RailMetric>,
    },
    Metric(RailMetric),
    Kv {
        rows: Vec<RailKvRow>,
    },
    Callout {
        #[serde(default)]
        tone: RailTone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        text: String,
    },
    Group {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<RailBadge>,
        #[serde(default)]
        open: bool,
        items: Vec<RailCheckItem>,
    },
    Choice {
        id: String,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    Toggle {
        id: String,
        label: String,
        #[serde(default)]
        value: bool,
    },
    Actions {
        buttons: Vec<RailButton>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<RailCell>>,
    },
    Log {
        lines: Vec<RailLogLine>,
    },
    Divider,
}

/// One collapsible section authored by an agent for the chat right sidebar.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailPanel {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<RailBadge>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Optional compact progress bar shown beneath the header even when folded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below_header: Option<RailProgress>,
    #[serde(default)]
    pub body: Vec<RailComponent>,
}

/// Scope of a right-sidebar panel: this chat tab only, or every chat in the
/// same worktree.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailScope {
    #[default]
    Tab,
    Worktree,
}

/// Who published a worktree-scoped right-sidebar panel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailSource {
    #[default]
    Agent,
    Automation,
}

/// A right-sidebar panel shared by every chat in a worktree.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeRailPanel {
    pub panel: RailPanel,
    #[serde(default)]
    pub source: RailSource,
    /// Optional human-readable owner (such as an automation script or agent name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Optional automation run ID when owned by a `sheprd-automate` run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    /// Unix timestamp in seconds when created or last updated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

impl WorktreeRailPanel {
    /// Checks the underlying panel and optional owner metadata.
    pub fn validate(&self) -> Result<(), RailError> {
        self.panel.validate()?;
        if let Some(owner) = &self.owner
            && (owner.is_empty() || !valid_text(owner, MAX_LABEL_BYTES, false))
        {
            return Err(RailError::InvalidText("owner"));
        }
        Ok(())
    }
}

/// Whether `id` is a safe ASCII slug for a panel or control.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_text(text: &str, max: usize, allow_newline: bool) -> bool {
    text.len() <= max
        && !text.chars().any(|ch| {
            if allow_newline && matches!(ch, '\n' | '\t') {
                return false;
            }
            ch.is_control()
        })
}

fn valid_https_url(url: &str) -> bool {
    url.starts_with("https://")
        && url.len() > "https://".len()
        && url.len() <= MAX_TEXT_BYTES
        && !url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
}

fn validate_badge(badge: &RailBadge) -> Result<(), RailError> {
    if badge.text.is_empty() || !valid_text(&badge.text, MAX_LABEL_BYTES, false) {
        return Err(RailError::InvalidText("badge.text"));
    }
    Ok(())
}

fn validate_progress(progress: &RailProgress) -> Result<(), RailError> {
    if let Some(id) = &progress.id
        && !valid_id(id)
    {
        return Err(RailError::InvalidId(id.clone()));
    }
    if let Some(label) = &progress.label
        && !valid_text(label, MAX_LABEL_BYTES, false)
    {
        return Err(RailError::InvalidText("progress.label"));
    }
    if let Some(caption) = &progress.caption
        && !valid_text(caption, MAX_LABEL_BYTES, false)
    {
        return Err(RailError::InvalidText("progress.caption"));
    }
    if progress.max == 0 && !progress.indeterminate && progress.segments.is_empty() {
        return Err(RailError::Bounds("progress.max"));
    }
    if progress.segments.len() > MAX_SEGMENTS {
        return Err(RailError::Bounds("progress.segments"));
    }
    for seg in &progress.segments {
        if !valid_text(&seg.label, MAX_LABEL_BYTES, false) {
            return Err(RailError::InvalidText("progress.segment.label"));
        }
    }
    Ok(())
}

fn validate_action(action: &RailAction) -> Result<(), RailError> {
    match action {
        RailAction::Draft { prompt } | RailAction::Send { prompt } => {
            if prompt.trim().is_empty() || !valid_text(prompt, MAX_ACTION_PROMPT_BYTES, true) {
                return Err(RailError::InvalidText("action.prompt"));
            }
        }
        RailAction::OpenUrl { url } => {
            if !valid_https_url(url) {
                return Err(RailError::InvalidUrl);
            }
        }
        RailAction::Copy { text } => {
            if text.is_empty() || !valid_text(text, MAX_TEXT_BYTES, true) {
                return Err(RailError::InvalidText("action.copy"));
            }
        }
        RailAction::MergePullRequest { url } => {
            if crate::PullRequest::parse(url).is_none() {
                return Err(RailError::InvalidPullRequest);
            }
        }
    }
    Ok(())
}

fn validate_button(button: &RailButton) -> Result<(), RailError> {
    if button.label.is_empty() || !valid_text(&button.label, MAX_LABEL_BYTES, false) {
        return Err(RailError::InvalidText("button.label"));
    }
    validate_action(&button.action)?;
    if button.when.len() > MAX_CONDITIONS {
        return Err(RailError::Bounds("button.when"));
    }
    for when in &button.when {
        if crate::PullRequest::parse(when.url()).is_none() {
            return Err(RailError::InvalidPullRequest);
        }
        if let RailWhen::GreptileBelow { score, .. } = when
            && !(1..=5).contains(score)
        {
            return Err(RailError::Bounds("when.score"));
        }
    }
    Ok(())
}

fn validate_check_items(items: &[RailCheckItem]) -> Result<(), RailError> {
    if items.len() > MAX_PANEL_ITEMS {
        return Err(RailError::Bounds("checklist.items"));
    }
    for item in items {
        if !valid_id(&item.id) {
            return Err(RailError::InvalidId(item.id.clone()));
        }
        if item.label.is_empty() || !valid_text(&item.label, MAX_LABEL_BYTES, false) {
            return Err(RailError::InvalidText("check.label"));
        }
        if let Some(detail) = &item.detail
            && !valid_text(detail, MAX_TEXT_BYTES, false)
        {
            return Err(RailError::InvalidText("check.detail"));
        }
        if let Some(badge) = &item.badge {
            validate_badge(badge)?;
        }
    }
    Ok(())
}

fn validate_metric(metric: &RailMetric) -> Result<(), RailError> {
    if !valid_text(&metric.label, MAX_LABEL_BYTES, false) {
        return Err(RailError::InvalidText("metric.label"));
    }
    if metric.value.is_empty() || !valid_text(&metric.value, MAX_LABEL_BYTES, false) {
        return Err(RailError::InvalidText("metric.value"));
    }
    if let Some(delta) = &metric.delta
        && !valid_text(delta, MAX_LABEL_BYTES, false)
    {
        return Err(RailError::InvalidText("metric.delta"));
    }
    Ok(())
}

fn validate_component(component: &RailComponent) -> Result<(), RailError> {
    match component {
        RailComponent::Text { text, .. } => {
            if !valid_text(text, MAX_TEXT_BYTES, true) {
                return Err(RailError::InvalidText("text"));
            }
        }
        RailComponent::Progress(progress) => validate_progress(progress)?,
        RailComponent::Score {
            id,
            label,
            value,
            max,
            hint,
            ..
        } => {
            if let Some(id) = id
                && !valid_id(id)
            {
                return Err(RailError::InvalidId(id.clone()));
            }
            if *max == 0 || *max > MAX_SEGMENTS as u8 || *value > *max {
                return Err(RailError::Bounds("score"));
            }
            if let Some(label) = label
                && !valid_text(label, MAX_LABEL_BYTES, false)
            {
                return Err(RailError::InvalidText("score.label"));
            }
            if let Some(hint) = hint
                && !valid_text(hint, MAX_LABEL_BYTES, false)
            {
                return Err(RailError::InvalidText("score.hint"));
            }
        }
        RailComponent::StatStrip { items } => {
            if items.is_empty() || items.len() > MAX_PANEL_ITEMS {
                return Err(RailError::Bounds("stat_strip.items"));
            }
            for item in items {
                if item.label.is_empty() || !valid_text(&item.label, MAX_LABEL_BYTES, false) {
                    return Err(RailError::InvalidText("stat.label"));
                }
                if let Some(icon) = &item.icon
                    && !valid_text(icon, MAX_ID_BYTES, false)
                {
                    return Err(RailError::InvalidText("stat.icon"));
                }
            }
        }
        RailComponent::Checklist { id, items } => {
            if let Some(id) = id
                && !valid_id(id)
            {
                return Err(RailError::InvalidId(id.clone()));
            }
            validate_check_items(items)?;
        }
        RailComponent::List { id, items } => {
            if let Some(id) = id
                && !valid_id(id)
            {
                return Err(RailError::InvalidId(id.clone()));
            }
            if items.len() > MAX_PANEL_ITEMS {
                return Err(RailError::Bounds("list.items"));
            }
            for item in items {
                if item.title.is_empty() || !valid_text(&item.title, MAX_LABEL_BYTES, false) {
                    return Err(RailError::InvalidText("list.title"));
                }
                if let Some(sub) = &item.subtitle
                    && !valid_text(sub, MAX_TEXT_BYTES, false)
                {
                    return Err(RailError::InvalidText("list.subtitle"));
                }
                if let Some(val) = &item.value
                    && !valid_text(val, MAX_LABEL_BYTES, false)
                {
                    return Err(RailError::InvalidText("list.value"));
                }
                if let Some(spark) = item.spark
                    && spark > 100
                {
                    return Err(RailError::Bounds("list.spark"));
                }
                if let Some(badge) = &item.badge {
                    validate_badge(badge)?;
                }
                if let Some(action) = &item.action {
                    validate_action(action)?;
                }
            }
        }
        RailComponent::Grid { cols, items } => {
            if !(2..=3).contains(cols) || items.is_empty() || items.len() > MAX_PANEL_ITEMS {
                return Err(RailError::Bounds("grid"));
            }
            for metric in items {
                validate_metric(metric)?;
            }
        }
        RailComponent::Metric(metric) => validate_metric(metric)?,
        RailComponent::Kv { rows } => {
            if rows.is_empty() || rows.len() > MAX_PANEL_ITEMS {
                return Err(RailError::Bounds("kv.rows"));
            }
            for row in rows {
                if row.key.is_empty() || !valid_text(&row.key, MAX_LABEL_BYTES, false) {
                    return Err(RailError::InvalidText("kv.key"));
                }
                if !valid_text(&row.value, MAX_TEXT_BYTES, false) {
                    return Err(RailError::InvalidText("kv.value"));
                }
                if let Some(url) = &row.url
                    && !valid_https_url(url)
                {
                    return Err(RailError::InvalidUrl);
                }
                if let Some(badge) = &row.badge {
                    validate_badge(badge)?;
                }
            }
        }
        RailComponent::Callout { title, text, .. } => {
            if let Some(title) = title
                && !valid_text(title, MAX_LABEL_BYTES, false)
            {
                return Err(RailError::InvalidText("callout.title"));
            }
            if text.is_empty() || !valid_text(text, MAX_TEXT_BYTES, true) {
                return Err(RailError::InvalidText("callout.text"));
            }
        }
        RailComponent::Group {
            id,
            title,
            badge,
            items,
            ..
        } => {
            if let Some(id) = id
                && !valid_id(id)
            {
                return Err(RailError::InvalidId(id.clone()));
            }
            if title.is_empty() || !valid_text(title, MAX_LABEL_BYTES, false) {
                return Err(RailError::InvalidText("group.title"));
            }
            if let Some(badge) = badge {
                validate_badge(badge)?;
            }
            validate_check_items(items)?;
        }
        RailComponent::Choice { id, options, value } => {
            if !valid_id(id) {
                return Err(RailError::InvalidId(id.clone()));
            }
            if options.is_empty() || options.len() > MAX_CHOICES {
                return Err(RailError::Bounds("choice.options"));
            }
            for opt in options {
                if opt.is_empty() || !valid_text(opt, MAX_LABEL_BYTES, false) {
                    return Err(RailError::InvalidText("choice.option"));
                }
            }
            if let Some(val) = value
                && !options.contains(val)
            {
                return Err(RailError::Bounds("choice.value"));
            }
        }
        RailComponent::Toggle { id, label, .. } => {
            if !valid_id(id) {
                return Err(RailError::InvalidId(id.clone()));
            }
            if label.is_empty() || !valid_text(label, MAX_LABEL_BYTES, false) {
                return Err(RailError::InvalidText("toggle.label"));
            }
        }
        RailComponent::Actions { buttons } => {
            if buttons.is_empty() || buttons.len() > MAX_ACTIONS {
                return Err(RailError::Bounds("actions.buttons"));
            }
            for button in buttons {
                validate_button(button)?;
            }
        }
        RailComponent::Table { columns, rows } => {
            if columns.is_empty()
                || columns.len() > MAX_TABLE_COLUMNS
                || rows.len() > MAX_PANEL_ITEMS
            {
                return Err(RailError::Bounds("table"));
            }
            for col in columns {
                if !valid_text(col, MAX_LABEL_BYTES, false) {
                    return Err(RailError::InvalidText("table.column"));
                }
            }
            for row in rows {
                if row.len() != columns.len() {
                    return Err(RailError::Bounds("table.row"));
                }
                for cell in row {
                    match cell {
                        RailCell::Text(text) => {
                            if !valid_text(text, MAX_LABEL_BYTES, false) {
                                return Err(RailError::InvalidText("table.cell"));
                            }
                        }
                        RailCell::Badge(badge) => validate_badge(badge)?,
                    }
                }
            }
        }
        RailComponent::Log { lines } => {
            if lines.len() > MAX_PANEL_ITEMS {
                return Err(RailError::Bounds("log.lines"));
            }
            for line in lines {
                if !valid_text(&line.text, MAX_TEXT_BYTES, false) {
                    return Err(RailError::InvalidText("log.line"));
                }
            }
        }
        RailComponent::Divider => {}
    }
    Ok(())
}

impl RailPanel {
    /// The panel as a client before protocol revision 15 reads it: without
    /// the buttons that merge or show on a condition, and without an action
    /// row left empty.
    pub fn without_live_buttons(&mut self) {
        self.body.retain_mut(|component| match component {
            RailComponent::Actions { buttons } => {
                buttons.retain(|button| !button.is_live());
                !buttons.is_empty()
            }
            _ => true,
        });
    }

    /// Whether any button needs protocol revision 15.
    pub fn has_live_buttons(&self) -> bool {
        self.body.iter().any(|component| {
            matches!(component, RailComponent::Actions { buttons } if buttons.iter().any(RailButton::is_live))
        })
    }

    /// Checks all identifiers, text lengths, URL schemes, and size caps.
    pub fn validate(&self) -> Result<(), RailError> {
        if !valid_id(&self.id) {
            return Err(RailError::InvalidId(self.id.clone()));
        }
        if self.title.is_empty() || !valid_text(&self.title, MAX_LABEL_BYTES, false) {
            return Err(RailError::InvalidTitle);
        }
        if let Some(icon) = &self.icon
            && !valid_id(icon)
        {
            return Err(RailError::InvalidId(icon.clone()));
        }
        if let Some(badge) = &self.badge {
            validate_badge(badge)?;
        }
        if let Some(progress) = &self.below_header {
            validate_progress(progress)?;
        }
        if self.body.len() > MAX_PANEL_COMPONENTS {
            return Err(RailError::TooManyComponents);
        }
        for component in &self.body {
            validate_component(component)?;
        }
        let encoded = serde_json::to_vec(self).map_err(|_| RailError::TooLarge)?;
        // The merge confirmation lives on buttons alone.
        let row_merges = self.body.iter().any(|component| {
            matches!(component, RailComponent::List { items, .. }
                if items.iter().any(|item| matches!(item.action, Some(RailAction::MergePullRequest { .. }))))
        });
        if row_merges {
            return Err(RailError::MergeOutsideButton);
        }
        if encoded.len() > MAX_PANEL_BYTES {
            return Err(RailError::TooLarge);
        }
        Ok(())
    }
}
