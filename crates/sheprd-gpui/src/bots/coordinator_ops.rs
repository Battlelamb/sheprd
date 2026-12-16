//! Blocking filesystem and SQLite workers for Coordinator Bots.
//!
//! Never call these functions on the GPUI UI thread; run them on
//! `cx.background_executor()`.

use super::coordinator::{BotDetail, BotSummary};
use sheprd_bots::{
    BotConfig, BotHome, BotSlug, ItemStatus, NewItem, Origin, Result as BotResult, Suggestion,
    SuggestionState,
};
use std::path::Path;
use uuid::Uuid;

pub(in crate::bots) fn load_bot_summaries_in(root: &Path, now: i64) -> BotResult<Vec<BotSummary>> {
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

pub(in crate::bots) fn load_bot_detail_in(root: &Path, slug: &BotSlug) -> BotResult<BotDetail> {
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

pub(in crate::bots) fn create_bot_in(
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

pub(in crate::bots) fn answer_item_in(
    root: &Path,
    slug: &BotSlug,
    number: i64,
    answer: &str,
    expected_version: Option<i64>,
    expected_ask: Option<&str>,
    now: i64,
) -> BotResult<(BotDetail, bool)> {
    let home = BotHome::open_in(root, slug.clone())?;
    let mut store = home.store()?;
    let _ = store.answer_item_checked(number, answer, expected_version, expected_ask, now)?;
    let pending = store.list_pending_deliveries(20).unwrap_or_default();
    let config = home.read_config()?;
    let mut delivered_live = false;
    if let Some(delivery) = pending.iter().rev().find(|d| d.item_number == Some(number))
        && sheprd_remote_control::bots::try_send_live_bot_prompt(
            config.home_endpoint_id.as_deref(),
            &delivery.prompt,
        )
    {
        let _ = store.mark_delivery_sent(delivery.id, now);
        delivered_live = true;
    }
    drop(store);
    Ok((load_bot_detail_in(root, slug)?, delivered_live))
}

pub(in crate::bots) fn add_item_in(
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

pub(in crate::bots) fn set_suggestion_state_in(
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

pub(in crate::bots) fn save_soul_in(
    root: &Path,
    slug: &BotSlug,
    content: &str,
) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?.write_soul(content)?;
    load_bot_detail_in(root, slug)
}

pub(in crate::bots) fn save_memory_in(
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

pub(in crate::bots) fn undo_memory_in(root: &Path, slug: &BotSlug) -> BotResult<BotDetail> {
    let _ = BotHome::open_in(root, slug.clone())?.undo_last_memory_snapshot()?;
    load_bot_detail_in(root, slug)
}

pub(in crate::bots) fn update_config_in<F>(
    root: &Path,
    slug: &BotSlug,
    now: i64,
    mutate: F,
) -> BotResult<BotDetail>
where
    F: FnOnce(&mut BotConfig) -> BotResult<()>,
{
    let home = BotHome::open_in(root, slug.clone())?;
    let _ = home.update_config(|config| {
        mutate(config)?;
        config.updated_at = now;
        Ok(())
    })?;
    load_bot_detail_in(root, slug)
}

pub(in crate::bots) fn toggle_trigger_in(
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

pub(in crate::bots) fn delete_trigger_in(
    root: &Path,
    slug: &BotSlug,
    id: Uuid,
) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?
        .store()?
        .delete_trigger(id)?;
    load_bot_detail_in(root, slug)
}

pub(in crate::bots) fn cancel_wait_in(
    root: &Path,
    slug: &BotSlug,
    id: Uuid,
) -> BotResult<BotDetail> {
    BotHome::open_in(root, slug.clone())?
        .store()?
        .cancel_wait(id)?;
    load_bot_detail_in(root, slug)
}

pub(in crate::bots) fn delete_bot_in(root: &Path, slug: &BotSlug) -> BotResult<()> {
    BotHome::open_in(root, slug.clone())?.delete()
}
