//! Coordinator Bot Home Chat launch, session continuity, MCP wiring, and
//! confirmed delivery of queued owner answers.

use super::coordinator::{self, BotDetail, PendingOp};
use crate::{
    SheprdWindow,
    chat::{brief::Brief, resume},
    core_terminals::Purpose,
    window::Flash,
};
use gpui::*;
use sheprd_bots::{BotConfig, BotHome, BotSlug, default_bots_root, preamble};
use sheprd_chat_protocol::{
    Agent, Command, OptionValue, Setting, Settings, restore::session_id_is_plain,
};
use sheprd_traces::StoreReadPool;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_DELIVERIES_PER_OPEN: usize = 20;
const NEW_CHAT_READY_TIMEOUT: Duration = Duration::from_secs(15);
const NEW_CHAT_READY_POLL: Duration = Duration::from_millis(200);

/// Builds the `--mcp-server` JSON payload attaching `sheprd-acp bot-mcp --bot <slug>`
/// to a Coordinator Bot's Home Chat session.
pub(super) fn bot_mcp_server_json(acp_program: &Path, slug: &BotSlug) -> Result<String, String> {
    let command = acp_program
        .to_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Could not encode sheprd-acp binary path as UTF-8.".to_owned())?;
    let payload = serde_json::json!({
        "name": "sheprd-bot",
        "command": command,
        "args": ["bot-mcp", "--bot", slug.as_str()],
        "env": [],
    });
    serde_json::to_string(&payload).map_err(|err| err.to_string())
}

/// Builds carried `sheprd-chat-protocol::Settings` selecting the bot's
/// configured model for a newly launched Home Chat.
pub(super) fn model_carry_settings(agent: Agent, model: &str) -> Option<Settings> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(Settings {
        agent: agent.name().to_owned(),
        auto_accept: false,
        mode: None,
        options: vec![Setting {
            id: "model".to_owned(),
            value: OptionValue::Choice {
                id: trimmed.to_owned(),
            },
        }],
    })
}

/// Builds the extra `sheprd-acp` CLI arguments (`--mcp-server`, optional `--load`)
/// for launching or resuming a bot's Home Chat.
pub(super) fn home_chat_extra_args(
    acp_program: &Path,
    slug: &BotSlug,
    resume_session_id: Option<&str>,
) -> Result<Vec<String>, String> {
    let mcp_json = bot_mcp_server_json(acp_program, slug)?;
    let mut args = vec!["--mcp-server".to_owned(), mcp_json];
    if let Some(session_id) = resume_session_id
        .map(str::trim)
        .filter(|id| !id.is_empty() && session_id_is_plain(id))
    {
        args.push("--load".to_owned());
        args.push(session_id.to_owned());
    }
    Ok(args)
}

/// Composes the opening brief or follow-up prompt for a Home Chat.
///
/// Queued owner answers (`pending_deliveries`) are intentionally NOT folded into
/// an unconfirmed launch brief — they are claimed and delivered only once the
/// live chat socket confirms acceptance via `Ack`.
pub(super) fn compose_home_chat_prompt(
    detail: &BotDetail,
    resuming: bool,
    extra_prompt: Option<&str>,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if !resuming {
        let first_run = detail.config.home_thread_id.is_none()
            && detail.config.home_session_id.is_none()
            && detail.config.home_endpoint_id.is_none()
            && detail.items.is_empty();
        parts.push(preamble::build_preamble(
            &detail.config,
            &detail.soul,
            &detail.memory,
            first_run,
        ));
    }
    if let Some(extra) = extra_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(extra.to_owned());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

struct PreparedHomeChat {
    resume_session_id: Option<String>,
    discovered_thread_id: Option<String>,
    brief: Option<Brief>,
}

fn prepare_home_chat_launch_in(
    detail: &BotDetail,
    agent: Agent,
    extra_prompt: Option<&str>,
    traces: Option<StoreReadPool>,
) -> Result<PreparedHomeChat, String> {
    let mut resume_session_id = detail
        .config
        .home_session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && session_id_is_plain(id))
        .map(str::to_owned)
        .or_else(|| {
            detail
                .config
                .home_thread_id
                .map(|id| id.to_string())
                .filter(|id| session_id_is_plain(id))
        });
    let mut discovered_thread_id = None;

    if resume_session_id.is_none()
        && let Some(pool) = traces.as_ref()
        && let Ok(rows) = resume::lookup(pool, &resume::Scope::Project(detail.home_path.clone()))
        && let Some(matched) = rows
            .into_iter()
            .find(|row| row.agent == agent && Path::new(&row.cwd) == detail.home_path.as_path())
    {
        discovered_thread_id = Some(matched.session.clone());
        resume_session_id = Some(matched.session);
    }

    let resuming = resume_session_id.is_some();
    let brief = match compose_home_chat_prompt(detail, resuming, extra_prompt) {
        Some(prompt) => Some(Brief::write(&prompt, None).map_err(|e| e.to_string())?),
        None => None,
    };

    Ok(PreparedHomeChat {
        resume_session_id,
        discovered_thread_id,
        brief,
    })
}

fn persist_home_chat_ids_in(
    root: &Path,
    slug: &BotSlug,
    endpoint_id: Option<String>,
    thread_id: Option<String>,
    now: i64,
) -> Result<(), String> {
    if endpoint_id.is_none() && thread_id.is_none() {
        return Ok(());
    }
    let home = BotHome::open_in(root, slug.clone()).map_err(|e| e.to_string())?;
    let _ = home
        .update_config(|cfg| {
            if let Some(ep) = endpoint_id {
                cfg.home_endpoint_id = Some(ep);
            }
            if let Some(tid) = thread_id {
                if let Ok(uuid) = uuid::Uuid::parse_str(&tid) {
                    cfg.home_thread_id = Some(uuid);
                }
                cfg.home_session_id = Some(tid);
            }
            cfg.updated_at = now;
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Claim and deliver any queued owner answers over the live `sheprd-acp` socket
/// for `endpoint_id`, marking each row sent ONLY after `ServerMessage::Ack`
/// confirms acceptance (and releasing the claim if delivery fails or the launch
/// never comes up).
fn deliver_pending_to_live_endpoint_in(
    root: &Path,
    slug: &BotSlug,
    endpoint_id: &str,
    wait_for_ready: Duration,
) {
    let Ok(home) = BotHome::open_in(root, slug.clone()) else {
        return;
    };
    let Ok(mut store) = home.store() else {
        return;
    };
    let Ok(existing) = store.list_pending_deliveries(1) else {
        return;
    };
    if existing.is_empty() {
        return;
    }

    let deadline = Instant::now() + wait_for_ready;
    for _ in 0..MAX_DELIVERIES_PER_OPEN {
        let now = coordinator::now_epoch_secs();
        let Ok(Some(delivery)) = store.claim_next_pending_delivery(now) else {
            break;
        };
        let mut accepted = false;
        loop {
            if sheprd_remote_control::bots::try_send_live_bot_prompt(
                Some(endpoint_id),
                &delivery.prompt,
            ) {
                accepted = true;
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(NEW_CHAT_READY_POLL);
        }
        if accepted {
            let _ = store.mark_delivery_sent(delivery.id, coordinator::now_epoch_secs());
        } else {
            let _ = store.release_delivery_claim(delivery.id);
            break;
        }
    }
}

impl SheprdWindow {
    /// If an open local Home Chat pane for the currently loaded bot has a live
    /// agent session ID not yet recorded in `bot.toml`, persist `home_session_id`
    /// in the background so future reopens resume the same conversation.
    pub(super) fn sync_open_home_thread_id(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.bots.coordinator.detail.as_ref() else {
            return;
        };
        let Some((_, _, Some(live_session_id))) = self.find_open_bot_home_pane(&detail.config)
        else {
            return;
        };
        if live_session_id.is_empty()
            || !session_id_is_plain(&live_session_id)
            || detail.config.home_session_id.as_deref() == Some(live_session_id.as_str())
        {
            return;
        }
        let slug = detail.config.slug.clone();
        if let Some(current) = &mut self.bots.coordinator.detail
            && current.config.slug == slug
        {
            if let Ok(uuid) = uuid::Uuid::parse_str(&live_session_id) {
                current.config.home_thread_id = Some(uuid);
            }
            current.config.home_session_id = Some(live_session_id.clone());
        }
        let now = coordinator::now_epoch_secs();
        cx.background_executor()
            .spawn(async move {
                if let Ok(root) = default_bots_root() {
                    let _ =
                        persist_home_chat_ids_in(&root, &slug, None, Some(live_session_id), now);
                }
            })
            .detach();
    }

    /// Finds an already-open local chat pane belonging to this bot's Home Chat,
    /// returning `(pane_id, endpoint_id, live_session_id)`.
    fn find_open_bot_home_pane(
        &self,
        config: &BotConfig,
    ) -> Option<(String, String, Option<String>)> {
        let ep = config.home_endpoint_id.as_deref();
        let tid_uuid = config.home_thread_id.map(|id| id.to_string());
        let tid = config.home_session_id.as_deref().or(tid_uuid.as_deref());
        if ep.is_none() && tid.is_none() {
            return None;
        }
        self.chats.panes().find_map(|pane| {
            if !pane.target.is_local() {
                return None;
            }
            let by_endpoint = ep.is_some_and(|want| pane.target.endpoint.to_string() == want);
            let by_thread = tid.is_some_and(|want| resume::runs(pane.session.transcript(), want));
            if by_endpoint || by_thread {
                let live_session_id = pane
                    .session
                    .transcript()
                    .session
                    .as_ref()
                    .map(|s| s.id.clone());
                Some((
                    pane.target.pane_id.clone(),
                    pane.target.endpoint.to_string(),
                    live_session_id,
                ))
            } else {
                None
            }
        })
    }

    pub(super) fn coord_open_home_chat(
        &mut self,
        extra_prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(active_slug) = self.bots.coordinator.active_detail_slug() else {
            return;
        };
        let Some(detail) = self.bots.coordinator.detail.clone() else {
            return;
        };
        if detail.config.slug != active_slug {
            return;
        }
        if self.bots.coordinator.begin_op(PendingOp::OpeningHomeChat)
            != coordinator::BeginOutcome::Started
        {
            return;
        }
        cx.notify();

        // Reuse an already-open local Home Chat pane instead of starting over.
        if let Some((pane_id, endpoint_id, live_session_id)) =
            self.find_open_bot_home_pane(&detail.config)
        {
            self.reuse_open_bot_home_chat(
                detail,
                pane_id,
                endpoint_id,
                live_session_id,
                extra_prompt,
                cx,
            );
            return;
        }

        let agent = detail
            .config
            .agent
            .parse::<Agent>()
            .ok()
            .or_else(|| {
                let offered = self.chat_agents();
                offered
                    .iter()
                    .copied()
                    .find(|a| *a == Agent::Claude)
                    .or_else(|| offered.first().copied())
            })
            .unwrap_or(Agent::Claude);
        let traces = resume::traces_pool(cx);
        let detail_for_bg = detail.clone();
        let work = cx.background_executor().spawn(async move {
            prepare_home_chat_launch_in(&detail_for_bg, agent, extra_prompt.as_deref(), traces)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.bots.coordinator.pending = None;
                match result {
                    Ok(prepared) => {
                        this.launch_coordinator_chat(agent, &detail, prepared, cx);
                    }
                    Err(err) => this.bots.coordinator.finish_error(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reuse_open_bot_home_chat(
        &mut self,
        detail: BotDetail,
        pane_id: String,
        endpoint_id: String,
        live_session_id: Option<String>,
        extra_prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.focus_chat_pane_by_id(&pane_id, cx);
        self.focus_chat_surface(&pane_id, cx);

        let slug = detail.config.slug.clone();
        let bot_name = detail.config.name.clone();
        let new_thread_id = live_session_id
            .filter(|id| !id.is_empty() && detail.config.home_session_id.as_deref() != Some(id));
        if let (Some(tid), Some(current)) = (&new_thread_id, &mut self.bots.coordinator.detail)
            && current.config.slug == slug
        {
            if let Ok(uuid) = uuid::Uuid::parse_str(tid) {
                current.config.home_thread_id = Some(uuid);
            }
            current.config.home_session_id = Some(tid.clone());
        }

        if let Some(text) = compose_home_chat_prompt(&detail, true, extra_prompt.as_deref())
            && let Some(pane) = self.chats.pane_mut(&pane_id)
        {
            let origin = Some(pane.target.origin(cx));
            let _ = pane.send(Command::Prompt {
                attachments: Vec::new(),
                origin,
                text,
            });
        }

        self.bots.coordinator.pending = None;
        self.show_flash(Flash::success(format!("Focused {bot_name} Home Chat")), cx);
        cx.notify();

        let now = coordinator::now_epoch_secs();
        cx.background_executor()
            .spawn(async move {
                if let Ok(root) = default_bots_root() {
                    let _ = persist_home_chat_ids_in(
                        &root,
                        &slug,
                        Some(endpoint_id.clone()),
                        new_thread_id,
                        now,
                    );
                    deliver_pending_to_live_endpoint_in(&root, &slug, &endpoint_id, Duration::ZERO);
                }
            })
            .detach();
    }

    fn launch_coordinator_chat(
        &mut self,
        agent: Agent,
        detail: &BotDetail,
        prepared: PreparedHomeChat,
        cx: &mut Context<Self>,
    ) {
        let home_path: PathBuf = detail.home_path.clone();
        let bot_name = detail.config.name.as_str();
        let slug = detail.config.slug.clone();

        let Some((scope, workspace)) = self.browser_key() else {
            discard_brief(prepared.brief);
            self.bots.coordinator.finish_error(format!(
                "Open a local workspace first so {bot_name} Home Chat can run in {}.",
                home_path.display()
            ));
            return;
        };
        if !matches!(self.chat_route(), Some(crate::chat::Route::Local)) || !scope.is_local() {
            discard_brief(prepared.brief);
            self.bots.coordinator.finish_error(format!(
                "Home Chat requires a local workspace route so {bot_name} runs in {}.",
                home_path.display()
            ));
            return;
        }
        let acp_program = match self.local_brief_program() {
            Ok(program) => program,
            Err(err) => {
                discard_brief(prepared.brief);
                self.bots.coordinator.finish_error(err.to_string());
                return;
            }
        };
        let extra_args = match home_chat_extra_args(
            &acp_program,
            &slug,
            prepared.resume_session_id.as_deref(),
        ) {
            Ok(args) => args,
            Err(err) => {
                discard_brief(prepared.brief);
                self.bots.coordinator.finish_error(err);
                return;
            }
        };
        let carry = model_carry_settings(agent, &detail.config.model);

        self.chats.brief = prepared.brief.clone();
        self.chats.extra_args = extra_args;
        let started = self.start_core_chat_tab_tracked(
            agent,
            Purpose::Tab {
                focus: true,
                scope,
                workspace,
                group: None,
            },
            Some(home_path.clone()),
            carry.as_ref(),
            cx,
        );
        self.chats.brief = None;
        self.chats.extra_args.clear();

        match started {
            Ok(endpoint) => {
                let endpoint_str = endpoint.to_string();
                let discovered_tid = prepared.discovered_thread_id.clone();
                if let Some(current) = &mut self.bots.coordinator.detail
                    && current.config.slug == slug
                {
                    current.config.home_endpoint_id = Some(endpoint_str.clone());
                    if let Some(tid) = &discovered_tid {
                        if let Ok(uuid) = uuid::Uuid::parse_str(tid) {
                            current.config.home_thread_id = Some(uuid);
                        }
                        current.config.home_session_id = Some(tid.clone());
                    }
                }
                let now = coordinator::now_epoch_secs();
                cx.background_executor()
                    .spawn(async move {
                        if let Ok(root) = default_bots_root() {
                            let _ = persist_home_chat_ids_in(
                                &root,
                                &slug,
                                Some(endpoint_str.clone()),
                                discovered_tid,
                                now,
                            );
                            // Deliver any queued owner answers ONLY after the
                            // newly spawned chat socket comes up and ACKs them.
                            deliver_pending_to_live_endpoint_in(
                                &root,
                                &slug,
                                &endpoint_str,
                                NEW_CHAT_READY_TIMEOUT,
                            );
                        }
                    })
                    .detach();
                let verb = if prepared.resume_session_id.is_some() {
                    "Resumed"
                } else {
                    "Opened"
                };
                self.show_flash(
                    Flash::success(format!(
                        "{verb} {bot_name} Home Chat in {}",
                        home_path.display()
                    )),
                    cx,
                );
            }
            Err(err) => {
                discard_brief(prepared.brief);
                self.bots.coordinator.finish_error(format!(
                    "Could not open {bot_name} Home Chat in {}: {err}",
                    home_path.display()
                ));
            }
        }
    }
}

fn discard_brief(brief: Option<Brief>) {
    if let Some(brief) = brief {
        let _ = std::thread::Builder::new()
            .name("sheprd-bot-brief-discard".into())
            .spawn(move || brief.discard());
    }
}
