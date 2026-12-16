//! Coordinator Bot Home Chat launch, session continuity, MCP wiring, and
//! pending owner-answer delivery.

use super::coordinator::{self, BotDetail, PendingOp};
use crate::{
    SheprdWindow,
    chat::{brief::Brief, resume},
    core_terminals::Purpose,
    window::Flash,
};
use gpui::*;
use sheprd_bots::{BotConfig, BotHome, BotSlug, PendingDelivery, default_bots_root, preamble};
use sheprd_chat_protocol::{
    Agent, Command, OptionValue, Setting, Settings, restore::session_id_is_plain,
};
use sheprd_traces::StoreReadPool;
use std::path::{Path, PathBuf};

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
/// - On a fresh Home Chat (`resuming == false`), always emits the bot preamble
///   followed by any queued owner answers and `extra_prompt`.
/// - On a resumed/already-open Home Chat (`resuming == true`), emits `None`
///   unless there are queued deliveries or an `extra_prompt` to send.
pub(super) fn compose_home_chat_prompt(
    detail: &BotDetail,
    resuming: bool,
    pending_deliveries: &[PendingDelivery],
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
    for delivery in pending_deliveries {
        let trimmed = delivery.prompt.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_owned());
        }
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
    delivery_ids: Vec<i64>,
}

fn prepare_home_chat_launch_in(
    root: &Path,
    detail: &BotDetail,
    agent: Agent,
    extra_prompt: Option<&str>,
    traces: Option<StoreReadPool>,
) -> Result<PreparedHomeChat, String> {
    let home = BotHome::open_in(root, detail.config.slug.clone()).map_err(|e| e.to_string())?;
    let pending = home
        .store()
        .and_then(|s| s.list_pending_deliveries(20))
        .unwrap_or_default();
    let delivery_ids: Vec<i64> = pending.iter().map(|d| d.id).collect();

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
    let brief = match compose_home_chat_prompt(detail, resuming, &pending, extra_prompt) {
        Some(prompt) => Some(Brief::write(&prompt, None).map_err(|e| e.to_string())?),
        None => None,
    };

    Ok(PreparedHomeChat {
        resume_session_id,
        discovered_thread_id,
        brief,
        delivery_ids,
    })
}

fn persist_home_chat_state_in(
    root: &Path,
    slug: &BotSlug,
    endpoint_id: Option<String>,
    thread_id: Option<String>,
    delivered_ids: &[i64],
    now: i64,
) -> Result<(), String> {
    let home = BotHome::open_in(root, slug.clone()).map_err(|e| e.to_string())?;
    if endpoint_id.is_some() || thread_id.is_some() {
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
    }
    if !delivered_ids.is_empty()
        && let Ok(mut store) = home.store()
    {
        for id in delivered_ids {
            let _ = store.mark_delivery_sent(*id, now);
        }
    }
    Ok(())
}

impl SheprdWindow {
    /// If an open local Home Chat pane for the currently loaded bot has a live
    /// agent session ID not yet recorded in `bot.json`, persist `home_thread_id`
    /// in the background so future reopens resume the same conversation.
    pub(super) fn sync_open_home_thread_id(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.bots.coordinator.detail.as_ref() else {
            return;
        };
        let Some((_, Some(live_session_id))) = self.find_open_bot_home_pane(&detail.config) else {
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
                    let _ = persist_home_chat_state_in(
                        &root,
                        &slug,
                        None,
                        Some(live_session_id),
                        &[],
                        now,
                    );
                }
            })
            .detach();
    }

    /// Finds an already-open local chat pane belonging to this bot's Home Chat,
    /// returning `(pane_id, live_session_id)`.
    fn find_open_bot_home_pane(&self, config: &BotConfig) -> Option<(String, Option<String>)> {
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
                Some((pane.target.pane_id.clone(), live_session_id))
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
        if let Some((pane_id, live_session_id)) = self.find_open_bot_home_pane(&detail.config) {
            self.reuse_open_bot_home_chat(detail, pane_id, live_session_id, extra_prompt, cx);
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
            let root = default_bots_root().map_err(|e| e.to_string())?;
            prepare_home_chat_launch_in(
                &root,
                &detail_for_bg,
                agent,
                extra_prompt.as_deref(),
                traces,
            )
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

        let now = coordinator::now_epoch_secs();
        let bg_slug = slug.clone();
        let bg_tid = new_thread_id.clone();
        let load_deliveries = cx.background_executor().spawn(async move {
            let root = default_bots_root().map_err(|e| e.to_string())?;
            let home = BotHome::open_in(&root, bg_slug.clone()).map_err(|e| e.to_string())?;
            if let Some(tid) = bg_tid {
                let _ = home.update_config(|cfg| {
                    if let Ok(uuid) = uuid::Uuid::parse_str(&tid) {
                        cfg.home_thread_id = Some(uuid);
                    }
                    cfg.home_session_id = Some(tid);
                    cfg.updated_at = now;
                    Ok(())
                });
            }
            let pending = home
                .store()
                .and_then(|s| s.list_pending_deliveries(20))
                .unwrap_or_default();
            Ok::<Vec<PendingDelivery>, String>(pending)
        });

        cx.spawn(async move |this, cx| {
            let pending = load_deliveries.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.bots.coordinator.pending = None;
                let delivery_ids: Vec<i64> = pending.iter().map(|d| d.id).collect();
                if let Some(text) =
                    compose_home_chat_prompt(&detail, true, &pending, extra_prompt.as_deref())
                    && let Some(pane) = this.chats.pane_mut(&pane_id)
                {
                    let origin = Some(pane.target.origin(cx));
                    if pane
                        .send(Command::Prompt {
                            attachments: Vec::new(),
                            origin,
                            text,
                        })
                        .is_ok()
                        && !delivery_ids.is_empty()
                    {
                        let mark_slug = slug.clone();
                        let mark_now = coordinator::now_epoch_secs();
                        cx.background_executor()
                            .spawn(async move {
                                if let Ok(root) = default_bots_root() {
                                    let _ = persist_home_chat_state_in(
                                        &root,
                                        &mark_slug,
                                        None,
                                        None,
                                        &delivery_ids,
                                        mark_now,
                                    );
                                }
                            })
                            .detach();
                    }
                }
                this.show_flash(Flash::success(format!("Focused {bot_name} Home Chat")), cx);
                cx.notify();
            });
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
                let delivery_ids = prepared.delivery_ids;
                let now = coordinator::now_epoch_secs();
                cx.background_executor()
                    .spawn(async move {
                        if let Ok(root) = default_bots_root() {
                            let _ = persist_home_chat_state_in(
                                &root,
                                &slug,
                                Some(endpoint_str),
                                discovered_tid,
                                &delivery_ids,
                                now,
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
