//! Owner-only coordinator bot API backed by `sheprd-bots`.
//!
//! Guest recipients never reach this module and guest `View` responses never
//! populate `coordinators` or `coordinator`.

use super::{Error, Owner, Result, View};
use serde::{Deserialize, Serialize};
use sheprd_bots::{
    BackgroundRun, BotConfig, BotHome, BotSlug, DreamConfig, Item, ItemActor, LookAroundConfig,
    Suggestion, SuggestionState, Trigger, Wait,
};
use std::path::{Path, PathBuf};

const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_OBSERVED_REPOS: usize = 64;
const MAX_ITEMS_DETAIL: usize = 200;
const MAX_SUGGESTIONS_DETAIL: usize = 200;
const MAX_RECENT_RUNS: usize = 50;

/// Compact coordinator bot status returned in list views.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorSummary {
    pub slug: BotSlug,
    pub name: String,
    pub agent: String,
    pub model: String,
    pub paused: bool,
    pub observed_repos: Vec<String>,
    pub needs_you_count: usize,
    pub open_suggestions_count: usize,
    pub active_items_count: usize,
    pub active_waits_count: usize,
    pub dream: DreamConfig,
    pub look_around: LookAroundConfig,
    pub can_undo_memory: bool,
}

/// Full coordinator bot snapshot returned for a selected bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorDetail {
    pub config: BotConfig,
    pub soul: String,
    pub memory: String,
    pub topics: Vec<String>,
    pub items: Vec<Item>,
    pub suggestions: Vec<Suggestion>,
    pub triggers: Vec<Trigger>,
    pub waits: Vec<Wait>,
    pub recent_runs: Vec<BackgroundRun>,
    pub can_undo_memory: bool,
}

/// Resolve coordinator bot storage root from `SHEPRD_BOTS_ROOT` (for tests)
/// or fall back to [`sheprd_bots::default_bots_root`].
pub(super) fn bots_root() -> Result<PathBuf> {
    if let Some(root) = std::env::var_os("SHEPRD_BOTS_ROOT")
        && !root.is_empty()
    {
        return Ok(PathBuf::from(root));
    }
    Ok(sheprd_bots::default_bots_root()?)
}

fn now_epoch() -> Result<i64> {
    i64::try_from(super::now()?).map_err(|_| Error::Clock)
}

fn invalid(msg: impl Into<String>) -> Error {
    sheprd_bots::Error::InvalidInput(msg.into()).into()
}

fn validate_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.chars().any(char::is_control) {
        return Err(invalid("bot name must be 1..=64 printable characters"));
    }
    Ok(trimmed.to_owned())
}

fn validate_agent(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(invalid("invalid agent identifier"));
    }
    Ok(trimmed.to_owned())
}

fn validate_model(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'?' | b'&' | b'#'))
        || trimmed.contains("..")
    {
        return Err(invalid("invalid model identifier"));
    }
    Ok(trimmed.to_owned())
}

fn clean_observed_repos(repos: Vec<String>) -> Result<Vec<String>> {
    if repos.len() > MAX_OBSERVED_REPOS {
        return Err(invalid(format!(
            "at most {MAX_OBSERVED_REPOS} observed repos allowed"
        )));
    }
    let mut cleaned = Vec::with_capacity(repos.len());
    for repo in repos {
        let trimmed = repo.trim();
        if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
            return Err(invalid("observed repo entries must be non-empty paths"));
        }
        if !cleaned.iter().any(|existing| existing == trimmed) {
            cleaned.push(trimmed.to_owned());
        }
    }
    Ok(cleaned)
}

fn validate_dream(dream: &DreamConfig) -> Result<()> {
    let bytes = dream.at.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return Err(invalid("dream.at must be formatted as HH:MM"));
    }
    let hour = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
    let minute = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
    if hour >= 24 || minute >= 60 {
        return Err(invalid("dream.at must be a valid 24-hour time"));
    }
    Ok(())
}

fn validate_look_around(la: &LookAroundConfig) -> Result<()> {
    if la.every_hours == 0 || la.every_hours > 168 {
        return Err(invalid("look_around.every_hours must be 1..=168"));
    }
    if la.start_hour > 23 || la.end_hour > 24 {
        return Err(invalid(
            "look_around hours must be within 0..=23 (start) and 0..=24 (end)",
        ));
    }
    if la.focus.len() > 1024
        || la
            .focus
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(invalid(
            "look_around.focus exceeds length or has control chars",
        ));
    }
    Ok(())
}

fn load_summary(home: &BotHome, now: i64) -> Result<CoordinatorSummary> {
    let config = home.read_config()?;
    let store = home.store()?;
    let needs_you_count = store.needs_you_count(now)?;
    let open_suggestions_count = store
        .list_suggestions(Some(SuggestionState::Open), MAX_SUGGESTIONS_DETAIL)?
        .len();
    let active_items_count = store.list_items(false, MAX_ITEMS_DETAIL)?.len();
    let active_waits_count = store.list_waits(true)?.len();
    let can_undo_memory = !home.list_snapshots()?.is_empty();
    Ok(CoordinatorSummary {
        slug: config.slug,
        name: config.name,
        agent: config.agent,
        model: config.model,
        paused: config.paused,
        observed_repos: config.observed_repos,
        needs_you_count,
        open_suggestions_count,
        active_items_count,
        active_waits_count,
        dream: config.dream,
        look_around: config.look_around,
        can_undo_memory,
    })
}

fn load_detail(home: &BotHome) -> Result<CoordinatorDetail> {
    let config = home.read_config()?;
    let soul = home.read_soul()?;
    let memory = home.read_memory()?;
    let topics = home
        .list_topics()?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let store = home.store()?;
    let items = store.list_items(true, MAX_ITEMS_DETAIL)?;
    let suggestions = store.list_suggestions(None, MAX_SUGGESTIONS_DETAIL)?;
    let triggers = store.list_triggers()?;
    let waits = store.list_waits(false)?;
    let recent_runs = store.recent_background_runs(None, MAX_RECENT_RUNS)?;
    let can_undo_memory = !home.list_snapshots()?.is_empty();
    Ok(CoordinatorDetail {
        config,
        soul,
        memory,
        topics,
        items,
        suggestions,
        triggers,
        waits,
        recent_runs,
        can_undo_memory,
    })
}

pub(super) fn list_summaries(bots_root: &Path) -> Result<Vec<CoordinatorSummary>> {
    let now = now_epoch()?;
    list_summaries_at(bots_root, now)
}

fn list_summaries_at(bots_root: &Path, now: i64) -> Result<Vec<CoordinatorSummary>> {
    let homes = BotHome::list_in(bots_root)?;
    let mut summaries = Vec::with_capacity(homes.len());
    for home in homes {
        summaries.push(load_summary(&home, now)?);
    }
    Ok(summaries)
}

fn open_bot(bots_root: &Path, slug: &str) -> Result<BotHome> {
    let parsed = BotSlug::parse(slug)?;
    Ok(BotHome::open_in(bots_root, parsed)?)
}

fn detail_view(bots_root: &Path, home: &BotHome, now: i64) -> Result<View> {
    let detail = load_detail(home)?;
    let coordinators = list_summaries_at(bots_root, now)?;
    Ok(View {
        coordinators,
        coordinator: Some(detail),
        ..View::default()
    })
}

/// Execute an owner-only coordinator bot action against `bots_root`.
pub(super) fn handle(bots_root: &Path, action: Owner) -> Result<View> {
    let now = now_epoch()?;
    match action {
        Owner::CoordinatorList => Ok(View {
            coordinators: list_summaries_at(bots_root, now)?,
            ..View::default()
        }),
        Owner::CoordinatorCreate {
            name,
            slug,
            agent,
            model,
            observed_repos,
            soul,
        } => {
            let name = validate_name(&name)?;
            let bot_slug = match slug {
                Some(raw) if !raw.trim().is_empty() => BotSlug::parse(&raw)?,
                _ => BotSlug::from_name(&name),
            };
            let mut config = BotConfig::new(bot_slug, name, now);
            if let Some(agent) = agent {
                config.agent = validate_agent(&agent)?;
            }
            if let Some(model) = model {
                config.model = validate_model(&model)?;
            }
            if let Some(repos) = observed_repos {
                config.observed_repos = clean_observed_repos(repos)?;
            }
            if let Some(ref content) = soul
                && content.len() > MAX_TEXT_BYTES
            {
                return Err(invalid("SOUL.md exceeds size limit"));
            }
            let home = BotHome::create_in(bots_root, &config, soul.as_deref())?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorRead { slug } => {
            let home = open_bot(bots_root, &slug)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorDelete { slug } => {
            let home = open_bot(bots_root, &slug)?;
            home.delete()?;
            Ok(View {
                coordinators: list_summaries_at(bots_root, now)?,
                ..View::default()
            })
        }
        Owner::CoordinatorUpdateConfig {
            slug,
            name,
            agent,
            model,
            observed_repos,
            paused,
            dream,
            look_around,
        } => {
            let home = open_bot(bots_root, &slug)?;
            let next_name = name.map(|n| validate_name(&n)).transpose()?;
            let next_agent = agent.map(|a| validate_agent(&a)).transpose()?;
            let next_model = model.map(|m| validate_model(&m)).transpose()?;
            let next_repos = observed_repos.map(clean_observed_repos).transpose()?;
            if let Some(ref d) = dream {
                validate_dream(d)?;
            }
            if let Some(ref l) = look_around {
                validate_look_around(l)?;
            }
            home.update_config(|config| {
                if let Some(name) = next_name {
                    config.name = name;
                }
                if let Some(agent) = next_agent {
                    config.agent = agent;
                }
                if let Some(model) = next_model {
                    config.model = model;
                }
                if let Some(repos) = next_repos {
                    config.observed_repos = repos;
                }
                if let Some(paused) = paused {
                    config.paused = paused;
                }
                if let Some(mut dream) = dream {
                    if dream.last_run_at.is_none() {
                        dream.last_run_at = config.dream.last_run_at;
                    }
                    if dream.last_through_at.is_none() {
                        dream.last_through_at = config.dream.last_through_at;
                    }
                    config.dream = dream;
                }
                if let Some(mut look_around) = look_around {
                    if look_around.last_run_at.is_none() {
                        look_around.last_run_at = config.look_around.last_run_at;
                    }
                    config.look_around = look_around;
                }
                config.updated_at = now;
                Ok(())
            })?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorSaveSoul { slug, content } => {
            let home = open_bot(bots_root, &slug)?;
            home.write_soul(&content)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorSaveMemory { slug, content } => {
            if content.len() > MAX_TEXT_BYTES {
                return Err(invalid("MEMORY.md exceeds size limit"));
            }
            let home = open_bot(bots_root, &slug)?;
            home.save_memory_with_snapshot(&content, now)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorUndoMemory { slug } => {
            let home = open_bot(bots_root, &slug)?;
            let _ = home.undo_last_memory_snapshot()?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorForgetMemory { slug, query } => {
            if query.trim().is_empty() {
                return Err(invalid("forget query cannot be empty"));
            }
            let home = open_bot(bots_root, &slug)?;
            let _ = home.forget_memory(&query)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorAnswerItem {
            slug,
            number,
            answer,
            expected_version,
            expected_ask,
        } => {
            let home = open_bot(bots_root, &slug)?;
            let config = home.read_config()?;
            let mut store = home.store()?;
            let (_item, delivery_id) = store.answer_item_checked(
                number,
                &answer,
                expected_version,
                expected_ask.as_deref(),
                now,
            )?;
            // Claim the delivery before attempting immediate live dispatch so
            // overlapping scheduler sweeps cannot send the same decision twice.
            if let Some(delivery) = store.claim_pending_delivery(delivery_id, now)? {
                if try_send_live_bot_prompt(config.home_endpoint_id.as_deref(), &delivery.prompt) {
                    let _ = store.mark_delivery_sent(delivery.id, now);
                } else {
                    let _ = store.release_delivery_claim(delivery.id);
                }
            }
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorUpdateItem {
            slug,
            number,
            update,
        } => {
            let home = open_bot(bots_root, &slug)?;
            let mut store = home.store()?;
            let _ = store.update_item(number, update, ItemActor::Owner, now)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorSetSuggestion { slug, id, state } => {
            let home = open_bot(bots_root, &slug)?;
            let config = home.read_config()?;
            let mut store = home.store()?;
            let previous_state = store.get_suggestion(id)?.state;
            let updated = store.set_suggestion_state(id, state, now)?;
            if state == SuggestionState::Accepted && previous_state != SuggestionState::Accepted {
                let prompt = format!(
                    "Owner accepted suggestion \"{}\":\n{}",
                    updated.title, updated.ask
                );
                let delivery_id = store.enqueue_delivery(None, "suggestion", &prompt, now)?;
                if let Some(delivery) = store.claim_pending_delivery(delivery_id, now)? {
                    if try_send_live_bot_prompt(
                        config.home_endpoint_id.as_deref(),
                        &delivery.prompt,
                    ) {
                        let _ = store.mark_delivery_sent(delivery.id, now);
                    } else {
                        let _ = store.release_delivery_claim(delivery.id);
                    }
                }
            }
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorCreateTrigger { slug, trigger } => {
            let home = open_bot(bots_root, &slug)?;
            let mut store = home.store()?;
            let _ = store.add_trigger(trigger, now)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorToggleTrigger { slug, id, enabled } => {
            let home = open_bot(bots_root, &slug)?;
            let mut store = home.store()?;
            let _ = store.set_trigger_enabled(id, enabled, now)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorDeleteTrigger { slug, id } => {
            let home = open_bot(bots_root, &slug)?;
            let mut store = home.store()?;
            store.delete_trigger(id)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorCreateWait { slug, wait } => {
            let home = open_bot(bots_root, &slug)?;
            let mut store = home.store()?;
            let _ = store.add_wait(wait, now)?;
            detail_view(bots_root, &home, now)
        }
        Owner::CoordinatorCancelWait { slug, id } => {
            let home = open_bot(bots_root, &slug)?;
            let mut store = home.store()?;
            store.cancel_wait(id)?;
            detail_view(bots_root, &home, now)
        }
        _ => Err(Error::Invalid),
    }
}

/// Deliver `prompt` directly to a local `sheprd-acp` Home Chat over its
/// user-private endpoint (Unix domain socket on Unix, DACL-verified named pipe
/// on Windows). Returns `true` only after the chat replies `ServerMessage::Ack`
/// with `rejected: None`.
///
/// Both reads and writes are strictly bounded (via per-I/O timeouts and an
/// overall deadline watchdog that invokes `Closer::close()` / `CancelIoEx`) so
/// one stalled Home Chat can never stall background workers or other bots.
pub fn try_send_live_bot_prompt(home_endpoint_id: Option<&str>, prompt: &str) -> bool {
    use sheprd_chat_protocol::{EndpointId, endpoint_address};
    use std::time::Duration;

    let Some(raw) = home_endpoint_id else {
        return false;
    };
    let Ok(endpoint) = raw.parse::<EndpointId>() else {
        return false;
    };
    let Some(address) = endpoint_address(&endpoint) else {
        return false;
    };
    try_send_live_bot_prompt_to_address(&address, prompt, Duration::from_secs(2))
}

pub(super) fn try_send_live_bot_prompt_to_address(
    address: &Path,
    prompt: &str,
    timeout: std::time::Duration,
) -> bool {
    use sheprd_chat_protocol::{
        ClientKind, ClientMessage, Command, CommandId, REVISION, ServerMessage, VERSION,
        read_frame, write_frame,
    };
    use sheprd_client::private_endpoint::Connection;
    use std::{sync::mpsc, thread};

    let Ok(conn) = Connection::connect(address, timeout) else {
        return false;
    };
    let Ok((mut reader, mut writer, closer)) = conn.split() else {
        return false;
    };
    let _ = reader.set_timeout(Some(timeout));
    let _ = writer.set_timeout(Some(timeout));
    let Ok(watchdog_closer) = closer.try_clone() else {
        closer.close();
        return false;
    };

    let prompt = prompt.to_owned();
    let (tx, rx) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("sheprd-bot-live-send".to_owned())
        .spawn(move || {
            let ok = (|| {
                if write_frame(
                    &mut writer,
                    &ClientMessage::Hello {
                        version: VERSION,
                        revision: REVISION,
                        client: ClientKind::Cli,
                        since: None,
                        drafts: false,
                        auth: false,
                        initial_tail: 0,
                        lazy_media: false,
                        viewed: false,
                    },
                )
                .is_err()
                {
                    return false;
                }
                let mut got_snapshot = false;
                for _ in 0..8 {
                    match read_frame::<_, ServerMessage>(&mut reader) {
                        Ok(Some(ServerMessage::Welcome { .. })) => continue,
                        Ok(Some(ServerMessage::Snapshot { transcript, .. })) => {
                            if transcript.read_only {
                                return false;
                            }
                            got_snapshot = true;
                            break;
                        }
                        _ => return false,
                    }
                }
                if !got_snapshot {
                    return false;
                }
                let id = CommandId::random();
                if write_frame(
                    &mut writer,
                    &ClientMessage::Command {
                        id,
                        command: Command::Prompt {
                            text: prompt,
                            attachments: Vec::new(),
                            origin: None,
                        },
                    },
                )
                .is_err()
                {
                    return false;
                }
                for _ in 0..16 {
                    match read_frame::<_, ServerMessage>(&mut reader) {
                        Ok(Some(ServerMessage::Ack {
                            id: ack_id,
                            rejected,
                        })) if ack_id == id => return rejected.is_none(),
                        Ok(Some(_)) => continue,
                        _ => return false,
                    }
                }
                false
            })();
            closer.close();
            let _ = tx.send(ok);
        });
    if spawned.is_err() {
        watchdog_closer.close();
        return false;
    }

    match rx.recv_timeout(timeout.saturating_mul(2)) {
        Ok(ok) => ok,
        Err(_) => {
            watchdog_closer.close();
            false
        }
    }
}
