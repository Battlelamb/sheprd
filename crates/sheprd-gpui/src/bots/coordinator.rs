//! Stateful Coordinator Bots (`sheprd-bots`) state, background I/O workers, and actions.
//!
//! All filesystem and SQLite operations run exclusively on GPUI's background executor.
//! In demo mode (`crate::demo::active()`), no `~/.config/sheprd/bots` reads or child
//! processes are ever started.

use crate::{SheprdWindow, multiline_input::MultilineInput};
use gpui::*;
use sheprd_bots::{
    BackgroundRun, BackgroundRunKind, BotConfig, BotHome, BotSlug, Error as BotError, Item,
    ItemStatus, MemorySnapshot, NewItem, Origin, Result as BotResult, Suggestion, SuggestionState,
    Trigger, TriggerSchedule, Wait, WaitKind, default_bots_root,
};
use sheprd_chat_protocol::Agent;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PanelMode {
    #[default]
    Coordinator,
    Shared,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CoordinatorTab {
    #[default]
    Home,
    MemorySoul,
    TriggersWaits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BotSummary {
    pub(super) slug: BotSlug,
    pub(super) name: String,
    pub(super) agent: String,
    pub(super) paused: bool,
    pub(super) observed_repos_count: usize,
    pub(super) needs_you_count: usize,
    pub(super) home_path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BotDetail {
    pub(super) home_path: PathBuf,
    pub(super) config: BotConfig,
    pub(super) soul: String,
    pub(super) memory: String,
    pub(super) snapshots: Vec<MemorySnapshot>,
    pub(super) items: Vec<Item>,
    pub(super) suggestions: Vec<Suggestion>,
    pub(super) triggers: Vec<Trigger>,
    pub(super) waits: Vec<Wait>,
    pub(super) background_runs: Vec<BackgroundRun>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PendingOp {
    LoadingList,
    LoadingBot(BotSlug),
    CreatingBot,
    TogglingPause(BotSlug),
    AnsweringItem(i64),
    AddingItem,
    UpdatingSuggestion(Uuid),
    SavingSoul,
    SavingMemory,
    UndoingMemory,
    UpdatingConfig,
    TogglingTrigger(Uuid),
    DeletingTrigger(Uuid),
    CancelingWait(Uuid),
    OpeningHomeChat,
    DeletingBot(BotSlug),
}

impl PendingOp {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::LoadingList => "Loading coordinator bots…",
            Self::LoadingBot(_) => "Loading bot home…",
            Self::CreatingBot => "Creating coordinator bot…",
            Self::TogglingPause(_) => "Updating bot pause state…",
            Self::AnsweringItem(_) => "Sending answer…",
            Self::AddingItem => "Adding work item…",
            Self::UpdatingSuggestion(_) => "Updating suggestion…",
            Self::SavingSoul => "Saving SOUL.md…",
            Self::SavingMemory => "Saving MEMORY.md…",
            Self::UndoingMemory => "Restoring previous MEMORY.md…",
            Self::UpdatingConfig => "Saving bot settings…",
            Self::TogglingTrigger(_) => "Updating trigger…",
            Self::DeletingTrigger(_) => "Deleting trigger…",
            Self::CancelingWait(_) => "Canceling wait…",
            Self::OpeningHomeChat => "Opening Home Chat…",
            Self::DeletingBot(_) => "Deleting coordinator bot…",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BeginOutcome {
    Started,
    Busy,
    BlockedByDemo,
}

#[derive(Clone, Copy)]
enum ClearOnOk {
    None,
    ItemTitle,
    RepoPath,
}

pub(super) struct CoordinatorInputs {
    pub(super) new_name: Entity<MultilineInput>,
    pub(super) new_slug: Entity<MultilineInput>,
    pub(super) new_soul: Entity<MultilineInput>,
    pub(super) new_item_title: Entity<MultilineInput>,
    pub(super) soul_editor: Entity<MultilineInput>,
    pub(super) memory_editor: Entity<MultilineInput>,
    pub(super) add_repo_path: Entity<MultilineInput>,
    pub(super) reply_inputs: HashMap<i64, Entity<MultilineInput>>,
}

#[derive(Default)]
pub(super) struct CoordinatorState {
    pub(super) demo_mode: bool,
    pub(super) loaded: bool,
    pub(super) bots: Vec<BotSummary>,
    pub(super) selected: Option<BotSlug>,
    pub(super) detail: Option<BotDetail>,
    pub(super) tab: CoordinatorTab,
    pub(super) creating: bool,
    pub(super) new_agent: String,
    pub(super) confirm_delete: bool,
    pub(super) pending: Option<PendingOp>,
    pub(super) error: Option<String>,
    pub(super) status_notice: Option<String>,
    pub(super) inputs: Option<CoordinatorInputs>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CoordinatorAction {
    Refresh,
    SelectBot(BotSlug),
    StartNewBot,
    CancelNewBot,
    PickNewAgent(Agent),
    CreateBot,
    SelectTab(CoordinatorTab),
    TogglePause,
    OpenHomeChat,
    AnswerItem { number: i64, answer: Option<String> },
    AcceptSuggestion(Uuid),
    DismissSuggestion(Uuid),
    AddItem,
    SaveSoul,
    SaveMemory,
    UndoMemory,
    AddObservedRepo(Option<String>),
    RemoveObservedRepo(usize),
    ToggleDreamEnabled,
    ToggleDreamIncludeObservedRepos,
    ToggleLookAroundEnabled,
    ToggleTrigger(Uuid),
    DeleteTrigger(Uuid),
    CancelWait(Uuid),
    RequestDeleteBot,
    ConfirmDeleteBot,
    CancelDeleteBot,
}

impl CoordinatorState {
    pub(super) fn set_demo_mode(&mut self, active: bool) {
        self.demo_mode = active;
        if active {
            self.loaded = true;
            self.pending = None;
            self.error = None;
            self.bots.clear();
            self.selected = None;
            self.detail = None;
        }
    }

    pub(super) fn total_needs_you(&self) -> usize {
        self.bots.iter().map(|b| b.needs_you_count).sum()
    }

    /// Synchronously marks an operation pending before spawning background work.
    pub(super) fn begin_op(&mut self, op: PendingOp) -> BeginOutcome {
        if self.demo_mode {
            self.pending = None;
            return BeginOutcome::BlockedByDemo;
        }
        if self.pending.is_some() {
            return BeginOutcome::Busy;
        }
        self.error = None;
        self.status_notice = None;
        self.pending = Some(op);
        BeginOutcome::Started
    }

    /// Clears pending, surfaces the error in place, and keeps drafts/selection intact.
    pub(super) fn finish_error(&mut self, message: impl Into<String>) {
        self.pending = None;
        self.error = Some(message.into());
    }

    pub(super) fn select_tab(&mut self, tab: CoordinatorTab) {
        self.tab = tab;
        self.error = None;
    }

    pub(super) fn start_new_bot(&mut self) {
        self.creating = true;
        self.confirm_delete = false;
        self.error = None;
        self.status_notice = None;
        if self.new_agent.is_empty() {
            self.new_agent = Agent::Claude.name().to_owned();
        }
    }

    pub(super) fn cancel_new_bot(&mut self) {
        self.creating = false;
        self.error = None;
    }

    pub(super) fn request_delete(&mut self) {
        if self.selected.is_some() {
            self.confirm_delete = true;
            self.error = None;
        }
    }

    pub(super) fn cancel_delete(&mut self) {
        self.confirm_delete = false;
    }

    pub(super) fn apply_list(&mut self, summaries: Vec<BotSummary>) -> Option<BotSlug> {
        self.loaded = true;
        self.pending = None;
        self.bots = summaries;
        if self.creating {
            return None;
        }
        let exists = self
            .selected
            .as_ref()
            .is_some_and(|slug| self.bots.iter().any(|b| &b.slug == slug));
        if !exists {
            self.selected = self.bots.first().map(|b| b.slug.clone());
            self.detail = None;
            self.confirm_delete = false;
        }
        self.selected.clone()
    }

    pub(super) fn apply_detail(&mut self, detail: BotDetail) {
        self.pending = None;
        self.creating = false;
        self.confirm_delete = false;
        let slug = detail.config.slug.clone();
        let needs_you_count = detail
            .items
            .iter()
            .filter(|i| i.status == ItemStatus::NeedsYou)
            .count();
        let summary = BotSummary {
            slug: slug.clone(),
            name: detail.config.name.clone(),
            agent: detail.config.agent.clone(),
            paused: detail.config.paused,
            observed_repos_count: detail.config.observed_repos.len(),
            needs_you_count,
            home_path: detail.home_path.clone(),
        };
        if let Some(existing) = self.bots.iter_mut().find(|b| b.slug == slug) {
            *existing = summary;
        } else {
            self.bots.push(summary);
            self.bots.sort_by(|a, b| a.slug.cmp(&b.slug));
        }
        self.selected = Some(slug);
        self.detail = Some(detail);
    }

    pub(super) fn apply_deleted(&mut self, slug: &BotSlug) -> Option<BotSlug> {
        self.pending = None;
        self.confirm_delete = false;
        self.bots.retain(|b| &b.slug != slug);
        if self.selected.as_ref() == Some(slug) {
            self.selected = self.bots.first().map(|b| b.slug.clone());
            self.detail = None;
        }
        self.selected.clone()
    }
}

pub(super) fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn resolve_new_bot_slug(name: &str, raw_slug: &str) -> BotResult<BotSlug> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return Err(BotError::InvalidInput("Enter a bot name first.".to_owned()));
    }
    let trimmed_slug = raw_slug.trim();
    if trimmed_slug.is_empty() {
        Ok(BotSlug::from_name(trimmed_name))
    } else {
        BotSlug::parse(trimmed_slug)
    }
}

pub(super) fn add_observed_repo_entry(repos: &mut Vec<String>, raw_path: &str) -> BotResult<()> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(BotError::InvalidInput(
            "Enter a repository path to observe.".to_owned(),
        ));
    }
    if repos.iter().any(|existing| existing == trimmed) {
        return Err(BotError::Conflict(format!(
            "Repository '{trimmed}' is already observed."
        )));
    }
    repos.push(trimmed.to_owned());
    Ok(())
}

pub(super) fn format_schedule(schedule: &TriggerSchedule) -> String {
    match schedule {
        TriggerSchedule::At { time, days, tz } => {
            let mut out = format!("At {time}");
            if let Some(d) = days.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                out.push_str(&format!(" · {d}"));
            }
            if let Some(z) = tz.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                out.push_str(&format!(" ({z})"));
            }
            out
        }
        TriggerSchedule::Every { interval } => format!("Every {interval}"),
        TriggerSchedule::Cron { expr, tz } => match tz.as_deref().map(str::trim) {
            Some(z) if !z.is_empty() => format!("Cron `{expr}` ({z})"),
            _ => format!("Cron `{expr}`"),
        },
    }
}

pub(super) fn format_wait_kind(kind: &WaitKind) -> String {
    match kind {
        WaitKind::Pr { repo, number } => format!("PR {repo}#{number}"),
        WaitKind::At { fire_at } => format!("Time · {}", format_timestamp(*fire_at)),
    }
}

pub(super) fn format_run_kind(kind: BackgroundRunKind) -> &'static str {
    match kind {
        BackgroundRunKind::Dream => "Dream",
        BackgroundRunKind::LookAround => "Look-around",
        BackgroundRunKind::Trigger => "Trigger",
        BackgroundRunKind::Wait => "Wait",
    }
}

pub(super) fn format_timestamp(epoch_secs: i64) -> String {
    chrono::DateTime::from_timestamp(epoch_secs, 0)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%b %e, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| epoch_secs.to_string())
}

// ---------------------------------------------------------------------------
// Blocking background worker functions (never call on the GPUI UI thread)
// ---------------------------------------------------------------------------

pub(super) fn load_bot_summaries_in(root: &Path, now: i64) -> BotResult<Vec<BotSummary>> {
    BotHome::list_in(root)?
        .into_iter()
        .map(|home| {
            let config = home.read_config()?;
            let needs_you_count = home
                .store()
                .and_then(|s| s.needs_you_count(now))
                .unwrap_or(0);
            Ok(BotSummary {
                slug: config.slug,
                name: config.name,
                agent: config.agent,
                paused: config.paused,
                observed_repos_count: config.observed_repos.len(),
                needs_you_count,
                home_path: home.path().to_path_buf(),
            })
        })
        .collect()
}

pub(super) fn load_bot_detail_in(root: &Path, slug: &BotSlug) -> BotResult<BotDetail> {
    let home = BotHome::open_in(root, slug.clone())?;
    let store = home.store()?;
    Ok(BotDetail {
        home_path: home.path().to_path_buf(),
        config: home.read_config()?,
        soul: home.read_soul()?,
        memory: home.read_memory()?,
        snapshots: home.list_snapshots()?,
        items: store.list_items(false, 100)?,
        suggestions: store.list_suggestions(Some(SuggestionState::Open), 50)?,
        triggers: store.list_triggers()?,
        waits: store.list_waits(true)?,
        background_runs: store.recent_background_runs(None, 20)?,
    })
}

pub(super) fn create_bot_in(
    root: &Path,
    name: &str,
    slug: BotSlug,
    agent: &str,
    soul: Option<&str>,
    now: i64,
) -> BotResult<BotDetail> {
    let mut config = BotConfig::new(slug.clone(), name.trim(), now);
    if !agent.trim().is_empty() {
        config.agent = agent.trim().to_owned();
    }
    let _ = BotHome::create_in(root, &config, soul.filter(|s| !s.trim().is_empty()))?;
    load_bot_detail_in(root, &slug)
}

pub(super) fn answer_item_in(
    root: &Path,
    slug: &BotSlug,
    number: i64,
    answer: &str,
    now: i64,
) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?
        .store()?
        .answer_item(number, answer, now)?;
    load_bot_detail_in(root, slug)
}

pub(super) fn add_item_in(
    root: &Path,
    slug: &BotSlug,
    title: &str,
    now: i64,
) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?.store()?.add_item(
        NewItem {
            title: title.trim().to_owned(),
            status: ItemStatus::Planned,
            origin: Origin::Desktop,
            ..Default::default()
        },
        now,
    )?;
    load_bot_detail_in(root, slug)
}

pub(super) fn set_suggestion_state_in(
    root: &Path,
    slug: &BotSlug,
    id: Uuid,
    state: SuggestionState,
    now: i64,
) -> BotResult<(Suggestion, BotDetail)> {
    let updated = BotHome::open_in(root, slug.clone())?
        .store()?
        .set_suggestion_state(id, state, now)?;
    Ok((updated, load_bot_detail_in(root, slug)?))
}

pub(super) fn save_soul_in(root: &Path, slug: &BotSlug, content: &str) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?.write_soul(content)?;
    load_bot_detail_in(root, slug)
}

pub(super) fn save_memory_in(
    root: &Path,
    slug: &BotSlug,
    content: &str,
    now: i64,
) -> BotResult<BotDetail> {
    let home = BotHome::open_in(root, slug.clone())?;
    let before = home.read_memory()?;
    if before != content {
        let _ = home.save_memory_snapshot(&before, now)?;
    }
    home.write_memory(content)?;
    load_bot_detail_in(root, slug)
}

pub(super) fn undo_memory_in(root: &Path, slug: &BotSlug) -> BotResult<BotDetail> {
    let _ = BotHome::open_in(root, slug.clone())?.undo_last_memory_snapshot()?;
    load_bot_detail_in(root, slug)
}

pub(super) fn update_config_in<F>(
    root: &Path,
    slug: &BotSlug,
    now: i64,
    mutate: F,
) -> BotResult<BotDetail>
where
    F: FnOnce(&mut BotConfig) -> BotResult<()>,
{
    let home = BotHome::open_in(root, slug.clone())?;
    let mut config = home.read_config()?;
    mutate(&mut config)?;
    config.updated_at = now;
    home.write_config(&config)?;
    load_bot_detail_in(root, slug)
}

pub(super) fn toggle_trigger_in(
    root: &Path,
    slug: &BotSlug,
    id: Uuid,
    now: i64,
) -> BotResult<BotDetail> {
    let home = BotHome::open_in(root, slug.clone())?;
    let mut store = home.store()?;
    let enabled = store.get_trigger(id)?.enabled;
    store.set_trigger_enabled(id, !enabled, now)?;
    drop(store);
    load_bot_detail_in(root, slug)
}

pub(super) fn delete_trigger_in(root: &Path, slug: &BotSlug, id: Uuid) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?
        .store()?
        .delete_trigger(id)?;
    load_bot_detail_in(root, slug)
}

pub(super) fn cancel_wait_in(root: &Path, slug: &BotSlug, id: Uuid) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?
        .store()?
        .cancel_wait(id)?;
    load_bot_detail_in(root, slug)
}

pub(super) fn delete_bot_in(root: &Path, slug: &BotSlug) -> BotResult<()> {
    BotHome::open_in(root, slug.clone())?.delete()
}

// ---------------------------------------------------------------------------
// GPUI window integration
// ---------------------------------------------------------------------------

impl SheprdWindow {
    pub(super) fn coordinator_action(&mut self, action: CoordinatorAction, cx: &mut Context<Self>) {
        if crate::demo::active() {
            self.bots.coordinator.set_demo_mode(true);
            match action {
                CoordinatorAction::SelectTab(tab) => self.bots.coordinator.select_tab(tab),
                CoordinatorAction::StartNewBot => {
                    self.bots.coordinator.error = Some(
                        "Coordinator bots are disabled in demo mode so ~/.config/sheprd/bots is untouched."
                            .to_owned(),
                    );
                }
                _ => {}
            }
            cx.notify();
            return;
        }

        match action {
            CoordinatorAction::SelectTab(tab) => {
                self.bots.coordinator.select_tab(tab);
                cx.notify();
            }
            CoordinatorAction::StartNewBot => {
                self.bots.coordinator.start_new_bot();
                cx.notify();
            }
            CoordinatorAction::CancelNewBot => {
                self.bots.coordinator.cancel_new_bot();
                cx.notify();
            }
            CoordinatorAction::PickNewAgent(agent) => {
                self.bots.coordinator.new_agent = agent.name().to_owned();
                cx.notify();
            }
            CoordinatorAction::RequestDeleteBot => {
                self.bots.coordinator.request_delete();
                cx.notify();
            }
            CoordinatorAction::CancelDeleteBot => {
                self.bots.coordinator.cancel_delete();
                cx.notify();
            }
            CoordinatorAction::Refresh => self.coord_refresh(cx),
            CoordinatorAction::SelectBot(slug) => self.coord_load_bot(slug, true, cx),
            CoordinatorAction::CreateBot => self.coord_create_bot(cx),
            CoordinatorAction::TogglePause => {
                if let Some(slug) = self.bots.coordinator.selected.clone() {
                    self.mutate_selected_config(
                        PendingOp::TogglingPause(slug),
                        ClearOnOk::None,
                        cx,
                        |c| {
                            c.paused = !c.paused;
                            Ok(())
                        },
                    );
                }
            }
            CoordinatorAction::OpenHomeChat => self.coord_open_home_chat(None, cx),
            CoordinatorAction::AnswerItem { number, answer } => {
                let text = answer.unwrap_or_else(|| {
                    self.bots
                        .coordinator
                        .inputs
                        .as_ref()
                        .and_then(|i| i.reply_inputs.get(&number))
                        .map(|v| v.read(cx).text().trim().to_owned())
                        .unwrap_or_default()
                });
                if text.trim().is_empty() {
                    self.bots.coordinator.error = Some("Enter a reply before sending.".to_owned());
                    cx.notify();
                    return;
                }
                self.spawn_selected_detail_op(
                    PendingOp::AnsweringItem(number),
                    false,
                    ClearOnOk::None,
                    Some(format!("Answered item #{number}. Moved back to Working.")),
                    cx,
                    move |root, slug, now| answer_item_in(root, slug, number, &text, now),
                );
            }
            CoordinatorAction::AcceptSuggestion(id) => self.coord_update_suggestion(id, true, cx),
            CoordinatorAction::DismissSuggestion(id) => self.coord_update_suggestion(id, false, cx),
            CoordinatorAction::AddItem => {
                let title = self
                    .bots
                    .coordinator
                    .inputs
                    .as_ref()
                    .map(|i| i.new_item_title.read(cx).text().trim().to_owned())
                    .unwrap_or_default();
                if title.is_empty() {
                    self.bots.coordinator.error =
                        Some("Enter a title for the new item.".to_owned());
                    cx.notify();
                    return;
                }
                self.spawn_selected_detail_op(
                    PendingOp::AddingItem,
                    false,
                    ClearOnOk::ItemTitle,
                    None,
                    cx,
                    move |root, slug, now| add_item_in(root, slug, &title, now),
                );
            }
            CoordinatorAction::SaveSoul => {
                let content = self
                    .bots
                    .coordinator
                    .inputs
                    .as_ref()
                    .map(|i| i.soul_editor.read(cx).text().to_owned())
                    .unwrap_or_default();
                self.spawn_selected_detail_op(
                    PendingOp::SavingSoul,
                    false,
                    ClearOnOk::None,
                    Some("Saved SOUL.md.".to_owned()),
                    cx,
                    move |root, slug, _| save_soul_in(root, slug, &content),
                );
            }
            CoordinatorAction::SaveMemory => {
                let content = self
                    .bots
                    .coordinator
                    .inputs
                    .as_ref()
                    .map(|i| i.memory_editor.read(cx).text().to_owned())
                    .unwrap_or_default();
                self.spawn_selected_detail_op(
                    PendingOp::SavingMemory,
                    false,
                    ClearOnOk::None,
                    Some("Saved MEMORY.md (previous snapshot kept for Undo).".to_owned()),
                    cx,
                    move |root, slug, now| save_memory_in(root, slug, &content, now),
                );
            }
            CoordinatorAction::UndoMemory => self.spawn_selected_detail_op(
                PendingOp::UndoingMemory,
                true,
                ClearOnOk::None,
                Some("Restored MEMORY.md from the last snapshot.".to_owned()),
                cx,
                |root, slug, _| undo_memory_in(root, slug),
            ),
            CoordinatorAction::AddObservedRepo(quick_path) => {
                let path = quick_path.unwrap_or_else(|| {
                    self.bots
                        .coordinator
                        .inputs
                        .as_ref()
                        .map(|i| i.add_repo_path.read(cx).text().trim().to_owned())
                        .unwrap_or_default()
                });
                if path.trim().is_empty() {
                    self.bots.coordinator.error =
                        Some("Enter a repository path to observe.".to_owned());
                    cx.notify();
                    return;
                }
                self.mutate_selected_config(
                    PendingOp::UpdatingConfig,
                    ClearOnOk::RepoPath,
                    cx,
                    move |c| add_observed_repo_entry(&mut c.observed_repos, &path),
                );
            }
            CoordinatorAction::RemoveObservedRepo(idx) => {
                self.mutate_selected_config(
                    PendingOp::UpdatingConfig,
                    ClearOnOk::None,
                    cx,
                    move |c| {
                        if idx < c.observed_repos.len() {
                            c.observed_repos.remove(idx);
                        }
                        Ok(())
                    },
                );
            }
            CoordinatorAction::ToggleDreamEnabled => {
                self.mutate_selected_config(PendingOp::UpdatingConfig, ClearOnOk::None, cx, |c| {
                    c.dream.enabled = !c.dream.enabled;
                    Ok(())
                });
            }
            CoordinatorAction::ToggleDreamIncludeObservedRepos => {
                self.mutate_selected_config(PendingOp::UpdatingConfig, ClearOnOk::None, cx, |c| {
                    c.dream.include_observed_repos = !c.dream.include_observed_repos;
                    Ok(())
                });
            }
            CoordinatorAction::ToggleLookAroundEnabled => {
                self.mutate_selected_config(PendingOp::UpdatingConfig, ClearOnOk::None, cx, |c| {
                    c.look_around.enabled = !c.look_around.enabled;
                    Ok(())
                });
            }
            CoordinatorAction::ToggleTrigger(id) => self.spawn_selected_detail_op(
                PendingOp::TogglingTrigger(id),
                false,
                ClearOnOk::None,
                None,
                cx,
                move |root, slug, now| toggle_trigger_in(root, slug, id, now),
            ),
            CoordinatorAction::DeleteTrigger(id) => self.spawn_selected_detail_op(
                PendingOp::DeletingTrigger(id),
                false,
                ClearOnOk::None,
                Some("Deleted trigger.".to_owned()),
                cx,
                move |root, slug, _| delete_trigger_in(root, slug, id),
            ),
            CoordinatorAction::CancelWait(id) => self.spawn_selected_detail_op(
                PendingOp::CancelingWait(id),
                false,
                ClearOnOk::None,
                Some("Canceled wait.".to_owned()),
                cx,
                move |root, slug, _| cancel_wait_in(root, slug, id),
            ),
            CoordinatorAction::ConfirmDeleteBot => self.coord_delete_bot(cx),
        }
    }

    fn mutate_selected_config<F>(
        &mut self,
        op: PendingOp,
        clear: ClearOnOk,
        cx: &mut Context<Self>,
        mutate: F,
    ) where
        F: FnOnce(&mut BotConfig) -> BotResult<()> + Send + 'static,
    {
        self.spawn_selected_detail_op(op, false, clear, None, cx, move |root, slug, now| {
            update_config_in(root, slug, now, mutate)
        });
    }

    fn spawn_selected_detail_op<F>(
        &mut self,
        op: PendingOp,
        sync_docs: bool,
        clear: ClearOnOk,
        notice: Option<String>,
        cx: &mut Context<Self>,
        work: F,
    ) where
        F: FnOnce(&Path, &BotSlug, i64) -> BotResult<BotDetail> + Send + 'static,
    {
        let Some(slug) = self.bots.coordinator.selected.clone() else {
            return;
        };
        if self.bots.coordinator.begin_op(op) != BeginOutcome::Started {
            return;
        }
        cx.notify();
        let now = now_epoch_secs();
        let job = cx.background_executor().spawn(async move {
            let root = default_bots_root()?;
            work(&root, &slug, now)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(detail) => {
                        this.bots.coordinator.apply_detail(detail);
                        this.bots.coordinator.status_notice = notice;
                        if let Some(inputs) = &this.bots.coordinator.inputs {
                            match clear {
                                ClearOnOk::None => {}
                                ClearOnOk::ItemTitle => {
                                    inputs.new_item_title.update(cx, |v, cx| v.clear(cx));
                                }
                                ClearOnOk::RepoPath => {
                                    inputs.add_repo_path.update(cx, |v, cx| v.clear(cx));
                                }
                            }
                        }
                        this.sync_detail_editors(sync_docs, cx);
                    }
                    Err(err) => this.bots.coordinator.finish_error(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn coord_update_suggestion(&mut self, id: Uuid, accept: bool, cx: &mut Context<Self>) {
        let Some(slug) = self.bots.coordinator.selected.clone() else {
            return;
        };
        if self
            .bots
            .coordinator
            .begin_op(PendingOp::UpdatingSuggestion(id))
            != BeginOutcome::Started
        {
            return;
        }
        cx.notify();
        let now = now_epoch_secs();
        let state = if accept {
            SuggestionState::Accepted
        } else {
            SuggestionState::Dismissed
        };
        let job = cx.background_executor().spawn(async move {
            set_suggestion_state_in(&default_bots_root()?, &slug, id, state, now)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((suggestion, detail)) => {
                        this.bots.coordinator.apply_detail(detail);
                        this.sync_detail_editors(false, cx);
                        if accept {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                suggestion.ask.clone(),
                            ));
                            let task = format!(
                                "Owner accepted suggestion \"{}\":\n{}",
                                suggestion.title, suggestion.ask
                            );
                            this.bots.coordinator.status_notice =
                                Some("Suggestion accepted and ask copied to clipboard.".to_owned());
                            this.coord_open_home_chat(Some(task), cx);
                        } else {
                            this.bots.coordinator.status_notice =
                                Some("Suggestion dismissed.".to_owned());
                        }
                    }
                    Err(err) => this.bots.coordinator.finish_error(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
