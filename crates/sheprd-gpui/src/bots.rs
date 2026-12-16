//! The Bots activity panel uses the same locked host store as the phone API.
//! Never execute shared turns in the workspace or show them in owner history.

mod coordinator;
mod render;
mod render_coordinator;
#[cfg(test)]
mod tests;

use crate::{
    SheprdWindow, chat::brief::Brief, core_terminals::Purpose, multiline_input::MultilineInput,
    sidebar::ActivityPanel, window::Flash,
};
use gpui::*;
use sheprd_bots::{BotSlug, ItemStatus, default_bots_root, preamble};
use sheprd_chat_protocol::Agent;
use sheprd_remote_control::{
    bots::{self, Backend, Chat, Owner, Profile, View as BotView},
    control,
};
use std::{collections::HashMap, path::PathBuf};
use uuid::Uuid;

#[derive(Clone, PartialEq)]
struct Destination {
    scope: crate::browser::Scope,
    workspace: String,
    folder: PathBuf,
}

#[derive(Default)]
pub(crate) struct State {
    mode: coordinator::PanelMode,
    coordinator: coordinator::CoordinatorState,
    inputs: Vec<Entity<MultilineInput>>,
    data: BotView,
    backend: Backend,
    selected: Option<Uuid>,
    thread: Option<Uuid>,
    busy: bool,
    error: Option<String>,
    confirm: Option<Action>,
    destination: Option<Destination>,
    inviting: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    List,
    Select(Uuid),
    Save,
    Delete,
    New,
    Open(Uuid),
    Send,
    Stop,
    Forget,
    Invite,
    Review,
    Revoke(Uuid),
    Copy(Uuid),
    Agent(&'static str),
    CurrentFolder,
    Backend(Backend),
    PickAcpAgent(Agent),
    SaveProviderKey,
    ClearProviderKey,
    Cancel,
    Confirm,
}

const NAME: usize = 0;
const MODEL: usize = 1;
const INSTRUCTIONS: usize = 2;
const SKILL: usize = 3;
const MEMORY: usize = 4;
const MESSAGE: usize = 5;
const PERSON: usize = 6;
const KEY: usize = 7;
const BRIEF: usize = 8;
const AGENT: usize = 9;
const FOLDER: usize = 10;
const ENDPOINT: usize = 11;
const ACP_COMMAND: usize = 12;
const PROVIDER_KEY: usize = 13;

fn parse_command_tokens(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('"') if c == '\\' => match chars.peek().copied() {
                Some(next @ ('"' | '\\')) => {
                    chars.next();
                    current.push(next);
                }
                _ => current.push('\\'),
            },
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                } else {
                    current.push('\\');
                }
            }
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn format_command_tokens(tokens: &[String]) -> String {
    tokens
        .iter()
        .map(|t| {
            let needs_quotes = t.is_empty()
                || t.chars()
                    .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'));
            if needs_quotes {
                let mut out = String::with_capacity(t.len() + 2);
                out.push('"');
                for c in t.chars() {
                    if matches!(c, '"' | '\\') {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push('"');
                out
            } else {
                t.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl SheprdWindow {
    pub(crate) fn ensure_bots(&mut self, cx: &mut Context<Self>) {
        if self.activity_section() != Some(ActivityPanel::Bots) {
            return;
        }
        self.ensure_coordinator_bots(cx);
        if !self.bots.inputs.is_empty() {
            return;
        }
        for _ in 0..=PROVIDER_KEY {
            self.bots.inputs.push(cx.new(|cx| {
                let mut input = MultilineInput::new(cx);
                input.set_appearance(self.config.ui.clone(), self.theme.clone(), cx);
                input
            }));
        }
        if !crate::demo::active() {
            self.bot_action(Action::List, cx);
        }
    }

    // Match start_chat_here, including kept workspaces and a terminal that
    // changed directory. A workspace root alone cannot identify a launch.
    fn bot_destination(&self, cx: &App) -> Option<Destination> {
        if self.chats.resume.is_some()
            || !matches!(self.chat_route(), Some(crate::chat::Route::Local))
        {
            return None;
        }
        let (scope, workspace) = self.browser_key()?;
        if !scope.is_local() {
            return None;
        }
        let folder = if let Some(tab) = self.core_chat_group_tab(None, cx) {
            let saved = cx.try_global::<crate::browser::Store>()?.get(tab)?;
            if saved.scope != scope || saved.workspace_id != workspace {
                return None;
            }
            let terminal = self.core_terminals.chat_split_at(tab)?;
            self.core_terminals.info(tab, &terminal)?.cwd.clone()?
        } else if self.kept_in_front().is_some() {
            self.front_workspace_cwd()?
        } else {
            let snapshot = self.live.snapshot.as_deref()?;
            let pane = snapshot
                .panes
                .iter()
                .find(|p| Some(&p.pane_id) == snapshot.focused_pane_id.as_ref())?;
            if pane.workspace_id != workspace {
                return None;
            }
            PathBuf::from(pane.foreground_cwd.as_ref().or(pane.cwd.as_ref())?)
        };
        folder.is_absolute().then_some(Destination {
            scope,
            workspace,
            folder,
        })
    }

    fn bot_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.bots.busy {
            return;
        }
        if matches!(action, Action::Agent(_)) {
            self.bots.destination = self.bot_destination(cx);
            if self.bots.destination.is_none() {
                self.bots.error =
                    Some("Choose a local workspace with a known folder first.".into());
                cx.notify();
                return;
            }
        }
        let page = &mut self.bots;
        page.error = None;
        let approved = action == Action::Confirm;
        let action = if approved {
            let Some(confirmed) = page.confirm.take() else {
                return;
            };
            confirmed
        } else {
            page.confirm = None;
            action
        };
        cx.notify();
        if matches!(
            action,
            Action::Delete | Action::Forget | Action::Revoke(_) | Action::Agent(_) | Action::Invite
        ) && !approved
        {
            page.confirm = Some(action);
            return;
        }
        let text = |n: usize| page.inputs[n].read(cx).text().trim().to_owned();
        let revision = page.data.revision;
        let selected = page.selected;
        let mut after = selected;
        let request = match action {
            Action::List => {
                after = None;
                Owner::List
            }
            Action::Select(bot) => {
                after = Some(bot);
                Owner::Read { bot }
            }
            Action::Backend(backend) => {
                if selected.is_none() || page.data.chats.is_empty() {
                    page.backend = backend;
                    if !backend.uses_endpoint() {
                        page.inputs[ENDPOINT].update(cx, |v, cx| v.clear(cx));
                    }
                    if backend != Backend::Acp {
                        page.inputs[ACP_COMMAND].update(cx, |v, cx| v.clear(cx));
                    }
                    page.inputs[PROVIDER_KEY].update(cx, |v, cx| v.clear(cx));
                }
                return;
            }
            Action::PickAcpAgent(agent) => {
                let current = text(AGENT);
                let next = if current == agent.name() {
                    ""
                } else {
                    agent.name()
                };
                page.inputs[AGENT].update(cx, |v, cx| v.set_text_quiet(next, cx));
                if !next.is_empty() {
                    page.inputs[ACP_COMMAND].update(cx, |v, cx| v.clear(cx));
                }
                return;
            }
            Action::SaveProviderKey => {
                let key = text(PROVIDER_KEY);
                if key.is_empty() {
                    page.error = Some("Enter an API key to save in ~/.config/sheprd.".into());
                    return;
                }
                Owner::SetKey {
                    provider: page.backend,
                    key,
                    bot: selected,
                }
            }
            Action::ClearProviderKey => Owner::SetKey {
                provider: page.backend,
                key: String::new(),
                bot: selected,
            },
            Action::Save => {
                let backend = page.backend;
                let profile = Profile {
                    name: text(NAME),
                    backend,
                    model: text(MODEL),
                    endpoint: if backend.uses_endpoint() {
                        text(ENDPOINT)
                    } else {
                        String::new()
                    },
                    agent: text(AGENT),
                    acp_command: if backend == Backend::Acp {
                        parse_command_tokens(&text(ACP_COMMAND))
                    } else {
                        Vec::new()
                    },
                    folder: text(FOLDER),
                    instructions: text(INSTRUCTIONS),
                    skill: text(SKILL),
                    memory: text(MEMORY),
                };
                match selected {
                    Some(bot) => Owner::Edit {
                        bot,
                        profile,
                        revision,
                    },
                    None => Owner::Create { profile, revision },
                }
            }
            Action::Cancel => return,
            Action::CurrentFolder => {
                let Some(path) = self.bot_destination(cx).map(|d| d.folder) else {
                    self.bots.error = Some("Choose a local workspace first.".into());
                    return;
                };
                let folder = path.display().to_string();
                self.bots.inputs[FOLDER].update(cx, |input, cx| input.set_text_quiet(&folder, cx));
                return;
            }
            Action::Open(id) => {
                page.thread = Some(id);
                page.inputs[MESSAGE].update(cx, |v, cx| v.clear(cx));
                return;
            }
            Action::Review => {
                page.inviting = !page.inviting;
                return;
            }
            _ => {
                let Some(bot) = selected else { return };
                match action {
                    Action::Delete => {
                        after = None;
                        Owner::Delete { bot, revision }
                    }
                    Action::Invite => Owner::Invite {
                        bot,
                        revision,
                        label: text(PERSON),
                        key: text(KEY),
                        brief: text(BRIEF),
                    },
                    Action::Revoke(grant) => Owner::Revoke { bot, grant },
                    Action::Copy(grant) => {
                        if !page.data.address.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                "{} {grant}",
                                page.data.address
                            )))
                        }
                        return;
                    }
                    Action::New => Owner::Chat {
                        bot,
                        request: Chat::New { revision },
                    },
                    Action::Stop => Owner::Chat {
                        bot,
                        request: Chat::Stop { revision },
                    },
                    Action::Forget | Action::Send => {
                        let Some(chat) = page.thread else { return };
                        let request = if action == Action::Forget {
                            Chat::Forget { chat, revision }
                        } else {
                            Chat::Send {
                                chat,
                                revision,
                                id: Uuid::new_v4(),
                                text: text(MESSAGE),
                            }
                        };
                        Owner::Chat { bot, request }
                    }
                    Action::Agent(name) => {
                        let Some(info) = page.data.bots.first() else {
                            return;
                        };
                        let p = &info.profile;
                        let name = if name.is_empty() {
                            p.agent.as_str()
                        } else {
                            name
                        };
                        let task = text(MESSAGE);
                        if task.is_empty() {
                            page.error = Some("Enter a task for the workspace agent.".into());
                            return;
                        }
                        let prompt = format!(
                            "You are {}. {}\n{}\n{}\n\n{}",
                            p.name, p.instructions, p.skill, p.memory, task
                        );
                        let name = name.to_owned();
                        let folder = p.folder.clone();
                        self.bot_agent(&name, &folder, prompt, cx);
                        return;
                    }
                    _ => return,
                }
            }
        };
        page.busy = true;
        let job = cx.background_executor().spawn(async move {
            let dir = crate::remote::state_dir().map_err(|e| e.to_string())?;
            let mut data = bots::owner(&dir, request).map_err(|e| e.to_string())?;
            if !data.invitations.is_empty()
                && let Ok(control::Response::Status(status)) =
                    control::request(&control::address(&dir), &control::Request::Status)
                && let Some(origin) = status.addresses.first()
            {
                data.address = format!("{origin} {}", status.fingerprint);
            }
            Ok::<_, String>(data)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.bots;
                page.busy = false;
                match result {
                    Err(e) => page.error = Some(e),
                    Ok(data) => {
                        if action == Action::Save {
                            after = data.bots.first().map(|b| b.id)
                        }
                        let switching = after != page.selected;
                        page.selected = after;
                        if switching
                            || matches!(action, Action::List | Action::Save | Action::Select(_))
                        {
                            let p = after
                                .and_then(|_| data.bots.first())
                                .map(|b| b.profile.clone())
                                .unwrap_or_default();
                            page.backend = p.backend;
                            let acp_cmd = format_command_tokens(&p.acp_command);
                            for (i, value) in [
                                (AGENT, &p.agent),
                                (FOLDER, &p.folder),
                                (ENDPOINT, &p.endpoint),
                                (ACP_COMMAND, &acp_cmd),
                            ] {
                                page.inputs[i].update(cx, |v, cx| v.set_text_quiet(value, cx));
                            }
                            for (i, value) in [p.name, p.model, p.instructions, p.skill, p.memory]
                                .iter()
                                .enumerate()
                            {
                                page.inputs[i].update(cx, |v, cx| v.set_text_quiet(value, cx));
                            }
                            page.inputs[PROVIDER_KEY].update(cx, |v, cx| v.clear(cx));
                            page.inviting = false;
                        }
                        if matches!(action, Action::SaveProviderKey | Action::ClearProviderKey) {
                            page.inputs[PROVIDER_KEY].update(cx, |v, cx| v.clear(cx));
                        }
                        if switching
                            || matches!(action, Action::New | Action::Forget | Action::Send)
                        {
                            page.inputs[MESSAGE].update(cx, |v, cx| v.clear(cx));
                        }
                        if switching || action == Action::Invite {
                            for input in &page.inputs[PERSON..=BRIEF] {
                                input.update(cx, |v, cx| v.clear(cx));
                            }
                            page.inviting = false;
                        }
                        if action == Action::New
                            || !data.chats.iter().any(|c| Some(c.id) == page.thread)
                        {
                            page.thread = data.chats.first().map(|c| c.id);
                        }
                        page.data = data;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn bot_agent(&mut self, name: &str, folder: &str, prompt: String, cx: &mut Context<Self>) {
        let Ok(agent) = name.parse::<Agent>() else {
            self.bots.error = Some("Choose an installed agent ID.".into());
            return;
        };
        let Some(target) = self.bots.destination.take() else {
            return;
        };
        if self.bot_destination(cx).as_ref() != Some(&target) {
            self.bots.error = Some("Workspace changed. Review the destination again.".into());
            return;
        }
        if !folder.is_empty() && target.folder != std::path::Path::new(folder) {
            self.bots.error = Some(format!("Select the saved workspace first: {folder}"));
            return;
        }
        self.bots.busy = true;
        let work = cx
            .background_executor()
            .spawn(async move { Brief::write(&prompt, None) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.bots.busy = false;
                match result {
                    Ok(brief)
                        if this.bot_destination(cx).as_ref() == Some(&target)
                            && this.activity_section() == Some(ActivityPanel::Bots) =>
                    {
                        this.start_chat_with_brief(agent, brief, cx);
                    }
                    Ok(brief) => {
                        cx.background_executor()
                            .spawn(async move { brief.discard() })
                            .detach();
                        this.bots.error = Some("Workspace changed. Nothing sent.".into());
                    }
                    Err(e) => this.bots.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn new_bot_input(&self, cx: &mut Context<Self>) -> Entity<MultilineInput> {
        cx.new(|cx| {
            let mut input = MultilineInput::new(cx);
            input.set_appearance(self.config.ui.clone(), self.theme.clone(), cx);
            input
        })
    }

    fn ensure_coordinator_bots(&mut self, cx: &mut Context<Self>) {
        if self.bots.coordinator.inputs.is_none() {
            self.bots.coordinator.inputs = Some(coordinator::CoordinatorInputs {
                new_name: self.new_bot_input(cx),
                new_slug: self.new_bot_input(cx),
                new_soul: self.new_bot_input(cx),
                new_item_title: self.new_bot_input(cx),
                soul_editor: self.new_bot_input(cx),
                memory_editor: self.new_bot_input(cx),
                add_repo_path: self.new_bot_input(cx),
                reply_inputs: HashMap::new(),
            });
            self.bots.coordinator.new_agent = Agent::Claude.name().to_owned();
        }
        if crate::demo::active() {
            self.bots.coordinator.set_demo_mode(true);
            return;
        }
        if !self.bots.coordinator.loaded && self.bots.coordinator.pending.is_none() {
            self.coordinator_action(coordinator::CoordinatorAction::Refresh, cx);
        }
    }

    fn set_bot_panel_mode(&mut self, mode: coordinator::PanelMode, cx: &mut Context<Self>) {
        if self.bots.mode == mode {
            return;
        }
        self.bots.mode = mode;
        if mode == coordinator::PanelMode::Coordinator {
            self.ensure_coordinator_bots(cx);
        }
        cx.notify();
    }

    fn sync_detail_editors(&mut self, sync_docs: bool, cx: &mut Context<Self>) {
        let Some(detail) = self.bots.coordinator.detail.clone() else {
            return;
        };
        let needs_ids: Vec<i64> = detail
            .items
            .iter()
            .filter(|i| i.status == ItemStatus::NeedsYou)
            .map(|i| i.number)
            .collect();
        let missing: Vec<i64> = self
            .bots
            .coordinator
            .inputs
            .as_ref()
            .map(|inputs| {
                needs_ids
                    .iter()
                    .copied()
                    .filter(|n| !inputs.reply_inputs.contains_key(n))
                    .collect()
            })
            .unwrap_or_default();
        let created: Vec<_> = missing
            .into_iter()
            .map(|n| (n, self.new_bot_input(cx)))
            .collect();
        if let Some(inputs) = &mut self.bots.coordinator.inputs {
            inputs.reply_inputs.extend(created);
            inputs.reply_inputs.retain(|n, _| needs_ids.contains(n));
            if sync_docs {
                inputs
                    .soul_editor
                    .update(cx, |v, cx| v.set_text_quiet(&detail.soul, cx));
                inputs
                    .memory_editor
                    .update(cx, |v, cx| v.set_text_quiet(&detail.memory, cx));
            }
        }
    }

    fn coord_open_home_chat(&mut self, extra_prompt: Option<String>, cx: &mut Context<Self>) {
        let Some(detail) = self.bots.coordinator.detail.clone() else {
            return;
        };
        if self
            .bots
            .coordinator
            .begin_op(coordinator::PendingOp::OpeningHomeChat)
            != coordinator::BeginOutcome::Started
        {
            return;
        }
        cx.notify();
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
        let first_run = detail.config.home_thread_id.is_none() && detail.items.is_empty();
        let mut prompt =
            preamble::build_preamble(&detail.config, &detail.soul, &detail.memory, first_run);
        if let Some(extra) = extra_prompt {
            prompt.push_str("\n\n");
            prompt.push_str(&extra);
        }
        let home_path = detail.home_path.clone();
        let bot_name = detail.config.name.clone();
        let work = cx
            .background_executor()
            .spawn(async move { Brief::write(&prompt, None) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.bots.coordinator.pending = None;
                match result {
                    Ok(brief) => {
                        this.launch_coordinator_chat(agent, &bot_name, home_path, brief, cx);
                    }
                    Err(err) => this.bots.coordinator.finish_error(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn launch_coordinator_chat(
        &mut self,
        agent: Agent,
        bot_name: &str,
        home_path: PathBuf,
        brief: Brief,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.chat_route(), Some(crate::chat::Route::Local))
            && let Some((scope, workspace)) = self.browser_key()
            && scope.is_local()
        {
            let fallback_brief = brief.clone();
            self.chats.brief = Some(brief);
            let started = self.start_core_chat_tab(
                agent,
                Purpose::Tab {
                    focus: true,
                    scope,
                    workspace,
                    group: None,
                },
                Some(home_path.clone()),
                None,
                cx,
            );
            self.chats.brief = None;
            if started.is_ok() {
                self.show_flash(
                    Flash::success(format!(
                        "Opened {bot_name} Home Chat in {}",
                        home_path.display()
                    )),
                    cx,
                );
                return;
            }
            self.start_chat_with_brief(agent, fallback_brief, cx);
            return;
        }
        self.start_chat_with_brief(agent, brief, cx);
        self.show_flash(
            Flash::hint(format!(
                "Started {bot_name} chat (home folder: {})",
                home_path.display()
            )),
            cx,
        );
    }

    fn coord_refresh(&mut self, cx: &mut Context<Self>) {
        if self
            .bots
            .coordinator
            .begin_op(coordinator::PendingOp::LoadingList)
            != coordinator::BeginOutcome::Started
        {
            return;
        }
        cx.notify();
        let now = coordinator::now_epoch_secs();
        let job = cx
            .background_executor()
            .spawn(async move { coordinator::load_bot_summaries_in(&default_bots_root()?, now) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(summaries) => {
                    let next = this.bots.coordinator.apply_list(summaries);
                    cx.notify();
                    if let Some(slug) = next {
                        this.coord_load_bot(slug, true, cx);
                    }
                }
                Err(err) => {
                    this.bots.coordinator.finish_error(err.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn coord_load_bot(&mut self, slug: BotSlug, sync_docs: bool, cx: &mut Context<Self>) {
        if self
            .bots
            .coordinator
            .begin_op(coordinator::PendingOp::LoadingBot(slug.clone()))
            != coordinator::BeginOutcome::Started
        {
            return;
        }
        self.bots.coordinator.creating = false;
        self.bots.coordinator.confirm_delete = false;
        self.bots.coordinator.selected = Some(slug.clone());
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { coordinator::load_bot_detail_in(&default_bots_root()?, &slug) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(detail) => {
                        this.bots.coordinator.apply_detail(detail);
                        this.sync_detail_editors(sync_docs, cx);
                    }
                    Err(err) => this.bots.coordinator.finish_error(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn coord_create_bot(&mut self, cx: &mut Context<Self>) {
        let Some(inputs) = &self.bots.coordinator.inputs else {
            return;
        };
        let name = inputs.new_name.read(cx).text().trim().to_owned();
        let raw_slug = inputs.new_slug.read(cx).text().trim().to_owned();
        let soul = inputs.new_soul.read(cx).text().to_owned();
        let agent = self.bots.coordinator.new_agent.clone();
        let slug = match coordinator::resolve_new_bot_slug(&name, &raw_slug) {
            Ok(slug) => slug,
            Err(err) => {
                self.bots.coordinator.error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        if self
            .bots
            .coordinator
            .begin_op(coordinator::PendingOp::CreatingBot)
            != coordinator::BeginOutcome::Started
        {
            return;
        }
        cx.notify();
        let now = coordinator::now_epoch_secs();
        let job = cx.background_executor().spawn(async move {
            coordinator::create_bot_in(&default_bots_root()?, &name, slug, &agent, Some(&soul), now)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(detail) => {
                        this.bots.coordinator.apply_detail(detail);
                        this.bots.coordinator.tab = coordinator::CoordinatorTab::Home;
                        if let Some(inputs) = &this.bots.coordinator.inputs {
                            inputs.new_name.update(cx, |v, cx| v.clear(cx));
                            inputs.new_slug.update(cx, |v, cx| v.clear(cx));
                            inputs.new_soul.update(cx, |v, cx| v.clear(cx));
                        }
                        this.sync_detail_editors(true, cx);
                    }
                    Err(err) => this.bots.coordinator.finish_error(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn coord_delete_bot(&mut self, cx: &mut Context<Self>) {
        let Some(slug) = self.bots.coordinator.selected.clone() else {
            return;
        };
        if self
            .bots
            .coordinator
            .begin_op(coordinator::PendingOp::DeletingBot(slug.clone()))
            != coordinator::BeginOutcome::Started
        {
            return;
        }
        cx.notify();
        let deleted = slug.clone();
        let job = cx
            .background_executor()
            .spawn(async move { coordinator::delete_bot_in(&default_bots_root()?, &slug) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    let next = this.bots.coordinator.apply_deleted(&deleted);
                    cx.notify();
                    if let Some(next_slug) = next {
                        this.coord_load_bot(next_slug, true, cx);
                    }
                }
                Err(err) => {
                    this.bots.coordinator.finish_error(err.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
