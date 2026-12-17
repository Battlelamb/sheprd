//! Per-host installation of missing ACP coding agents and inline headless
//! sign-in / API-key entry inside Settings > Chat > Agents. Works for both
//! Local and connected remote (SSH, DigitalOcean relay-SSH, Cloud, WSL) hosts.
// i18n: migrated

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicBool},
    time::Duration,
};

use gpui::{prelude::*, *};
use sheprd_chat_protocol::{
    Agent, AgentInstallStage, AgentInstallStatus, AuthPrompt, AuthState, MAX_AUTH_CODE_BYTES,
};
use sheprd_client::{
    ConnectTarget, ScriptLimits,
    agent_manage::{
        auth::{self, AuthEvent, AuthRunner},
        install, search_path, update,
    },
};

use super::super::{SettingsWindow, ui};
use crate::{config::corners, direction::Logical, i18n::fl, search_input::SearchInput};

/// Limits for running an agent installation script on a remote host.
const REMOTE_INSTALL_LIMITS: ScriptLimits = ScriptLimits {
    output: 512 * 1024,
    idle: Duration::from_secs(180),
};

/// Limits for storing an API key on a remote host via stdin.
const REMOTE_SAVE_LIMITS: ScriptLimits = ScriptLimits {
    output: 8 * 1024,
    idle: Duration::from_secs(20),
};

struct ActiveDesktopAuth {
    id: u64,
    host_key: Option<String>,
    host_label: String,
    endpoint_id: String,
    agent: Agent,
    prompt: AuthPrompt,
    runner: Option<Arc<Mutex<AuthRunner>>>,
    code_input: Entity<SearchInput>,
    notice: Option<String>,
    _poll: Option<Task<()>>,
}

impl Drop for ActiveDesktopAuth {
    fn drop(&mut self) {
        if let Some(runner) = self.runner.take() {
            runner.lock().unwrap_or_else(PoisonError::into_inner).stop();
        }
    }
}

/// State owned by `ChatAgentsState` for installing missing agents and signing
/// into installed ones on any host.
#[derive(Default)]
pub(super) struct AgentManageState {
    installs: HashMap<(Option<String>, Agent), AgentInstallStatus>,
    remote_updates: HashMap<(String, Agent), AgentInstallStatus>,
    auth: Option<ActiveDesktopAuth>,
    next_auth_id: u64,
}

impl SettingsWindow {
    fn next_chat_auth_id(&mut self) -> u64 {
        self.chat_agents.manage.next_auth_id += 1;
        self.chat_agents.manage.next_auth_id
    }

    fn endpoint_target(&self, endpoint_id: &str, cx: &App) -> Option<ConnectTarget> {
        let source = self.source.upgrade()?;
        let source = source.read(cx);
        source
            .endpoints
            .iter()
            .find(|ep| ep.id == endpoint_id)
            .map(|ep| ep.connection.target.clone())
    }

    /// Starts installing a missing ACP agent on either Local or a remote host
    /// off the UI thread, then re-probes that host's agent inventory.
    pub(super) fn install_chat_agent(
        &mut self,
        host_key: Option<String>,
        endpoint_id: String,
        agent: Agent,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.endpoint_target(&endpoint_id, cx) else {
            return;
        };
        let supported = if target.is_remote() {
            install::is_installable_unix(agent)
        } else {
            install::is_installable(agent)
        };
        if !supported {
            return;
        }
        let key = (host_key.clone(), agent);
        if self
            .chat_agents
            .manage
            .installs
            .get(&key)
            .is_some_and(|st| st.stage == AgentInstallStage::Installing)
        {
            return;
        }
        // Immediate synchronous feedback before spawning background work.
        self.chat_agents.manage.installs.insert(
            key.clone(),
            AgentInstallStatus::installing(fl!("settings-chat-agent-installing")),
        );
        cx.notify();

        let cannot_install_msg = fl!("settings-chat-agent-cannot-install");
        let job = cx.background_executor().spawn(async move {
            if !target.is_remote() {
                install::install_agent_local(agent, |_| {}).map_err(|e| e.to_string())
            } else {
                let script = install::unix_install_script(agent)
                    .ok_or_else(|| cannot_install_msg.clone())?;
                let cancelled = AtomicBool::new(false);
                crate::chat::remote_route::with_command(&target, &script, &cancelled, |command| {
                    let mut out = Vec::new();
                    sheprd_client::run_script_command(
                        command,
                        std::io::empty(),
                        &mut out,
                        REMOTE_INSTALL_LIMITS,
                        &cancelled,
                    )
                    .map(|_| ())
                    .map_err(|e| e.to_string())
                })
                .map_err(|e| e.to_string())?
            }
        });

        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.chat_agents.manage.installs.remove(&key);
                        if let Some(source) = this.source.upgrade() {
                            source.update(cx, |window, cx| {
                                window.probe_chat_agents_for(&endpoint_id, true, cx);
                            });
                        }
                    }
                    Err(message) => {
                        this.chat_agents
                            .manage
                            .installs
                            .insert(key, AgentInstallStatus::failed(message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Triggers an immediate update pass for all installed local agent CLIs.
    pub(super) fn update_all_local_chat_agents(&mut self, cx: &mut Context<Self>) {
        if crate::cli_updater::CliUpdater::check_now(cx) {
            cx.notify();
        }
    }

    /// Updates a single installed agent CLI on Local (through [`crate::cli_updater::CliUpdater`])
    /// or on a connected remote host off the UI thread.
    pub(super) fn update_chat_agent(
        &mut self,
        host_key: Option<String>,
        endpoint_id: String,
        agent: Agent,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = host_key else {
            if crate::cli_updater::CliUpdater::update_agent(agent, cx) {
                cx.notify();
            }
            return;
        };
        let Some(target) = self.endpoint_target(&endpoint_id, cx) else {
            return;
        };
        let key = (host, agent);
        if self
            .chat_agents
            .manage
            .remote_updates
            .get(&key)
            .is_some_and(|st| st.stage == AgentInstallStage::Installing)
        {
            return;
        }
        // Immediate synchronous feedback before spawning background work.
        self.chat_agents.manage.remote_updates.insert(
            key.clone(),
            AgentInstallStatus::installing(fl!("settings-chat-agent-updating")),
        );
        cx.notify();

        let unsupported_msg = fl!("settings-chat-agent-update-unsupported");
        let job = cx.background_executor().spawn(async move {
            let script =
                update::unix_update_script(agent).ok_or_else(|| unsupported_msg.clone())?;
            let cancelled = AtomicBool::new(false);
            crate::chat::remote_route::with_command(&target, &script, &cancelled, |command| {
                let mut out = Vec::new();
                sheprd_client::run_script_command(
                    command,
                    std::io::empty(),
                    &mut out,
                    REMOTE_INSTALL_LIMITS,
                    &cancelled,
                )
                .map(|_| ())
                .map_err(|e| e.to_string())
            })
            .map_err(|e| e.to_string())?
        });

        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.chat_agents.manage.remote_updates.remove(&key);
                        if let Some(source) = this.source.upgrade() {
                            source.update(cx, |window, cx| {
                                window.probe_chat_agents_for(&endpoint_id, true, cx);
                            });
                        }
                    }
                    Err(message) => {
                        this.chat_agents
                            .manage
                            .remote_updates
                            .insert(key, AgentInstallStatus::failed(message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Returns `(status_note, is_updating, is_failed)` for `agent` on `host_key`.
    pub(super) fn chat_agent_update_status(
        &self,
        host_key: Option<&str>,
        agent: Agent,
        cx: &App,
    ) -> (Option<String>, bool, bool) {
        if let Some(host) = host_key {
            let status = self
                .chat_agents
                .manage
                .remote_updates
                .get(&(host.to_owned(), agent));
            let updating = status.is_some_and(|st| st.stage == AgentInstallStage::Installing);
            let failed = status.is_some_and(|st| st.stage == AgentInstallStage::Failed);
            let note = status.and_then(|st| st.detail.clone());
            return (note, updating, failed);
        }
        let Some(entry) = crate::cli_updater::CliUpdater::entry(agent, cx) else {
            return (None, false, false);
        };
        use crate::cli_updater::CliUpdateStage;
        match entry.stage {
            CliUpdateStage::Idle => (None, false, false),
            CliUpdateStage::Updating { step } => (Some(step), true, false),
            CliUpdateStage::Updated {
                current: Some(version),
                ..
            } => (
                Some(fl!("settings-chat-agent-updated", version = version)),
                false,
                false,
            ),
            CliUpdateStage::Updated { current: None, .. } => {
                (Some(fl!("settings-chat-agent-updated-plain")), false, false)
            }
            CliUpdateStage::UpToDate {
                version: Some(version),
                ..
            } => (
                Some(fl!("settings-chat-agent-up-to-date", version = version)),
                false,
                false,
            ),
            CliUpdateStage::UpToDate { version: None, .. } => (
                Some(fl!("settings-chat-agent-up-to-date-plain")),
                false,
                false,
            ),
            CliUpdateStage::Skipped { reason } => (Some(reason), false, false),
            CliUpdateStage::Failed { message } => (Some(message), false, true),
        }
    }

    /// Opens the inline sign-in panel for an installed agent on `host_key`.
    pub(super) fn open_chat_agent_auth(
        &mut self,
        host_key: Option<String>,
        host_label: String,
        endpoint_id: String,
        agent: Agent,
        cx: &mut Context<Self>,
    ) {
        let ui_cfg = self.config.ui.clone();
        let theme = self.theme.clone();
        let input = cx.new(SearchInput::new);
        input.update(cx, |input, cx| {
            input.set_appearance(ui_cfg, theme, cx);
            input.set_placeholder(&fl!("settings-chat-agent-auth-code-placeholder"), cx);
            input.set_masked(true, cx);
        });
        let prompt = auth::prompt_for(
            agent,
            fl!(
                "settings-chat-agent-auth-choose",
                agent = agent.display_name(),
                host = host_label.as_str()
            ),
        );
        let id = self.next_chat_auth_id();
        self.chat_agents.manage.auth = Some(ActiveDesktopAuth {
            id,
            host_key,
            host_label,
            endpoint_id,
            agent,
            prompt,
            runner: None,
            code_input: input,
            notice: None,
            _poll: None,
        });
        cx.notify();
    }

    fn close_chat_agent_auth(&mut self, cx: &mut Context<Self>) {
        self.chat_agents.manage.auth = None;
        cx.notify();
    }

    fn start_chat_agent_auth_method(&mut self, method_id: String, cx: &mut Context<Self>) {
        let Some((agent, endpoint_id)) = self
            .chat_agents
            .manage
            .auth
            .as_ref()
            .map(|active| (active.agent, active.endpoint_id.clone()))
        else {
            return;
        };
        let methods = auth::methods_for(agent);
        let Some(chosen) = methods.iter().find(|m| m.id == method_id) else {
            return;
        };
        let chosen_name = chosen.name.clone();
        let attempt_id = self.next_chat_auth_id();
        let Some(active) = self.chat_agents.manage.auth.as_mut() else {
            return;
        };
        active.id = attempt_id;
        if let Some(runner) = active.runner.take() {
            runner.lock().unwrap_or_else(PoisonError::into_inner).stop();
        }
        active._poll = None;
        active.notice = None;
        active.code_input.update(cx, |input, cx| input.clear(cx));

        if method_id == "api_key" {
            active.runner = Some(Arc::new(Mutex::new(AuthRunner::api_key(agent))));
            active.prompt = AuthPrompt {
                agent: agent.name().to_owned(),
                agent_name: agent.display_name().to_owned(),
                methods,
                state: AuthState::InProgress {
                    method_id,
                    url: None,
                    user_code: None,
                    instructions: fl!(
                        "settings-chat-agent-auth-api-key-instructions",
                        agent = agent.display_name(),
                        id = agent.name()
                    ),
                    expects_code: true,
                    code_label: Some(fl!("settings-chat-agent-auth-api-key-label")),
                },
            };
            cx.notify();
            return;
        }

        let Some(target) = self.endpoint_target(&endpoint_id, cx) else {
            return;
        };
        let code_label = fl!("settings-chat-agent-auth-code-label");
        let no_login_msg = fl!(
            "settings-chat-agent-auth-no-command",
            agent = agent.display_name()
        );
        let Some(active) = self.chat_agents.manage.auth.as_mut() else {
            return;
        };
        active.prompt = AuthPrompt {
            agent: agent.name().to_owned(),
            agent_name: agent.display_name().to_owned(),
            methods: methods.clone(),
            state: AuthState::InProgress {
                method_id: method_id.clone(),
                url: None,
                user_code: None,
                instructions: fl!(
                    "settings-chat-agent-auth-starting",
                    method = chosen_name.as_str()
                ),
                expects_code: false,
                code_label: Some(code_label.clone()),
            },
        };
        cx.notify();

        let method_for_bg = method_id.clone();
        let spawned = cx.background_executor().spawn(async move {
            if !target.is_remote() {
                let home = std::env::home_dir();
                let cwd = home
                    .clone()
                    .unwrap_or_else(|| std::path::PathBuf::from("/"));
                let path = search_path(std::env::var_os("PATH").as_deref(), home.as_deref());
                AuthRunner::spawn_cli(agent, &method_for_bg, &cwd, Some(&path))
                    .map_err(|e| e.to_string())
            } else {
                let (script, expects_code) = auth::remote_login_script(agent, &method_for_bg)
                    .ok_or_else(|| no_login_msg.clone())?;
                let program_label = agent.name().to_owned();
                let err_program = program_label.clone();
                Ok(AuthRunner::spawn_scoped(
                    agent,
                    &method_for_bg,
                    expects_code,
                    program_label,
                    move |stop, run| {
                        crate::chat::remote_route::with_command(&target, &script, stop, run)
                            .map_err(|source| sheprd_client::agent_manage::Error::Spawn {
                                program: err_program,
                                source,
                            })?
                    },
                ))
            }
        });

        let poll = cx.spawn(async move |this, cx| {
            let runner = match spawned.await {
                Ok(runner) => Arc::new(Mutex::new(runner)),
                Err(message) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(active) = this.chat_agents.manage.auth.as_mut()
                            && active.id == attempt_id
                        {
                            active.prompt.state = AuthState::Failed { message };
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let attached = this
                .update(cx, |this, _| {
                    if let Some(active) = this.chat_agents.manage.auth.as_mut()
                        && active.id == attempt_id
                    {
                        active.runner = Some(Arc::clone(&runner));
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !attached {
                runner.lock().unwrap_or_else(PoisonError::into_inner).stop();
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let events = runner
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain();
                if events.is_empty() {
                    continue;
                }
                let mut done = false;
                let updated = this.update(cx, |this, cx| {
                    let Some(active) = this.chat_agents.manage.auth.as_mut() else {
                        done = true;
                        return;
                    };
                    if active.id != attempt_id {
                        done = true;
                        return;
                    }
                    for event in events {
                        match event {
                            AuthEvent::Progress {
                                url,
                                user_code,
                                instructions,
                                expects_code,
                            } => {
                                active.prompt.state = AuthState::InProgress {
                                    method_id: method_id.clone(),
                                    url,
                                    user_code,
                                    instructions,
                                    expects_code,
                                    code_label: Some(code_label.clone()),
                                };
                            }
                            AuthEvent::Succeeded => {
                                active.runner = None;
                                active.notice = Some(fl!(
                                    "settings-chat-agent-auth-done",
                                    agent = agent.display_name(),
                                    host = active.host_label.as_str()
                                ));
                                done = true;
                            }
                            AuthEvent::Failed(message) => {
                                active.runner = None;
                                active.prompt.state = AuthState::Failed { message };
                                done = true;
                            }
                        }
                    }
                    cx.notify();
                });
                if done || updated.is_err() {
                    break;
                }
            }
        });

        if let Some(active) = self.chat_agents.manage.auth.as_mut()
            && active.id == attempt_id
        {
            active._poll = Some(poll);
        }
    }

    fn submit_chat_agent_auth_code(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.chat_agents.manage.auth.as_mut() else {
            return;
        };
        let value = active.code_input.read(cx).text().trim().to_owned();
        if value.is_empty() || value.len() > MAX_AUTH_CODE_BYTES || value.contains(['\n', '\r']) {
            active.prompt.state = AuthState::Failed {
                message: fl!("settings-chat-agent-auth-invalid-code"),
            };
            cx.notify();
            return;
        }
        let attempt_id = active.id;
        let agent = active.agent;
        let endpoint_id = active.endpoint_id.clone();
        let host_label = active.host_label.clone();
        let is_api_key = active.runner.as_ref().is_some_and(|r| {
            r.lock().unwrap_or_else(PoisonError::into_inner).method_id == "api_key"
        });
        active.code_input.update(cx, |input, cx| input.clear(cx));

        if is_api_key {
            let Some(target) = self.endpoint_target(&endpoint_id, cx) else {
                return;
            };
            let var_name = auth::api_key_env_var(agent, &value).to_owned();
            let job = cx.background_executor().spawn(async move {
                if !target.is_remote() {
                    auth::save_api_key(agent, &value).map_err(|e| e.to_string())
                } else {
                    let script = auth::remote_save_api_key_script(agent, &var_name);
                    let payload = format!("{value}\n");
                    let cancelled = AtomicBool::new(false);
                    crate::chat::remote_route::with_command(
                        &target,
                        &script,
                        &cancelled,
                        |command| {
                            let mut out = Vec::new();
                            sheprd_client::run_script_command(
                                command,
                                payload.as_bytes(),
                                &mut out,
                                REMOTE_SAVE_LIMITS,
                                &cancelled,
                            )
                            .map(|_| var_name.clone())
                            .map_err(|e| e.to_string())
                        },
                    )
                    .map_err(|e| e.to_string())?
                }
            });
            cx.spawn(async move |this, cx| {
                let res = job.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(active) = this.chat_agents.manage.auth.as_mut()
                        && active.id == attempt_id
                    {
                        match res {
                            Ok(var_name) => {
                                active.runner = None;
                                active.notice = Some(fl!(
                                    "settings-chat-agent-auth-saved",
                                    var = var_name,
                                    agent = agent.display_name(),
                                    host = host_label.as_str()
                                ));
                            }
                            Err(message) => {
                                active.prompt.state = AuthState::Failed { message };
                            }
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }

        if let Some(runner) = active.runner.as_ref()
            && let Err(error) = runner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .send_input(&value)
        {
            active.prompt.state = AuthState::Failed {
                message: error.to_string(),
            };
            cx.notify();
        }
    }

    /// Renders the optional inline Sign-In panel when opened for `selected_host`.
    pub(super) fn render_chat_agent_auth_panel(
        &self,
        selected_host: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let active = self.chat_agents.manage.auth.as_ref()?;
        if active.host_key.as_deref() != selected_host {
            return None;
        }
        let theme = &self.theme;
        let mut panel = div()
            .mt(px(10.))
            .p(px(12.))
            .rounded(px(corners::PANEL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .flex()
            .flex_col()
            .gap(px(8.));

        let header = div()
            .row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!(
                        "settings-chat-agent-auth-title",
                        agent = active.agent.display_name(),
                        host = active.host_label.as_str()
                    )),
            )
            .child(
                ui::button(
                    theme,
                    "chat-agent-auth-close",
                    fl!("settings-chat-agent-auth-close"),
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| this.close_chat_agent_auth(cx))),
            );
        panel = panel.child(header);

        if let Some(notice) = &active.notice {
            panel = panel.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(theme.ink(theme.palette[2])))
                    .child(notice.clone()),
            );
            return Some(panel);
        }

        let render_methods = |methods: &[sheprd_chat_protocol::AuthOption],
                              cx: &mut Context<Self>| {
            let mut row = div().row().flex_wrap().gap(px(6.));
            for method in methods {
                let id = method.id.clone();
                let btn = ui::button(
                    theme,
                    format!("chat-agent-auth-method-{}", method.id),
                    method.name.clone(),
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.start_chat_agent_auth_method(id.clone(), cx);
                }));
                row = row.child(btn);
            }
            row
        };

        match &active.prompt.state {
            AuthState::Required { message } => {
                panel = panel
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme.subtext()))
                            .child(message.clone()),
                    )
                    .child(render_methods(&active.prompt.methods, cx));
            }
            AuthState::InProgress {
                url,
                user_code,
                instructions,
                expects_code,
                ..
            } => {
                panel = panel.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.subtext()))
                        .child(instructions.clone()),
                );
                let mut actions = div().row().flex_wrap().items_center().gap(px(6.));
                if let Some(url) = url.clone() {
                    actions = actions.child(
                        ui::button(
                            theme,
                            "chat-agent-auth-open-url",
                            fl!("settings-chat-agent-auth-open-link"),
                            true,
                        )
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    );
                }
                if let Some(code) = user_code.clone() {
                    let copy_code = code.clone();
                    actions = actions.child(
                        ui::button(
                            theme,
                            "chat-agent-auth-copy-code",
                            fl!("settings-chat-agent-auth-copy-code", code = code),
                            true,
                        )
                        .on_click(move |_, _, cx| {
                            crate::window::clipboard::write::write_item(
                                ClipboardItem::new_string(copy_code.clone()),
                                cx,
                            );
                        }),
                    );
                }
                if url.is_some() || user_code.is_some() {
                    panel = panel.child(actions);
                } else if !*expects_code {
                    panel = panel.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme.subtext()))
                            .child(fl!("settings-chat-agent-auth-waiting")),
                    );
                }
                if *expects_code {
                    panel = panel.child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(6.))
                            .child(div().flex_1().min_w_0().child(active.code_input.clone()))
                            .child(
                                ui::button(
                                    theme,
                                    "chat-agent-auth-submit",
                                    fl!("settings-chat-agent-auth-submit"),
                                    true,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.submit_chat_agent_auth_code(cx);
                                    },
                                )),
                            ),
                    );
                }
            }
            AuthState::Failed { message } => {
                panel = panel
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme.ink(theme.palette[1])))
                            .child(message.clone()),
                    )
                    .child(render_methods(&active.prompt.methods, cx));
            }
        }
        Some(panel)
    }

    /// Renders the "Install missing agents" card below the installed agents card
    /// when any installable agent is absent on the selected online host.
    pub(super) fn render_missing_chat_agents_card(
        &self,
        host_key: Option<String>,
        host_label: &str,
        endpoint_id: &str,
        installed: &[Agent],
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let is_remote = self
            .endpoint_target(endpoint_id, cx)
            .is_some_and(|target| target.is_remote());
        let missing: Vec<Agent> = Agent::ALL
            .iter()
            .copied()
            .filter(|agent| {
                let installable = if is_remote {
                    install::is_installable_unix(*agent)
                } else {
                    install::is_installable(*agent)
                };
                installable && !installed.contains(agent)
            })
            .collect();
        if missing.is_empty() {
            return None;
        }
        let theme = &self.theme;
        let mut card = ui::card(theme);
        let count = missing.len();
        for (index, agent) in missing.into_iter().enumerate() {
            let status = self
                .chat_agents
                .manage
                .installs
                .get(&(host_key.clone(), agent));
            let installing = status.is_some_and(|st| st.stage == AgentInstallStage::Installing);
            let failed_msg = status.and_then(|st| {
                (st.stage == AgentInstallStage::Failed)
                    .then_some(st.detail.clone())
                    .flatten()
            });
            let desc = if installing {
                status
                    .and_then(|st| st.detail.clone())
                    .unwrap_or_else(|| fl!("settings-chat-agent-installing"))
            } else if let Some(err) = failed_msg {
                err
            } else {
                fl!("settings-chat-agent-not-installed", host = host_label)
            };
            let btn_label = if installing {
                fl!("settings-chat-agent-installing")
            } else if status.is_some_and(|st| st.stage == AgentInstallStage::Failed) {
                fl!("settings-chat-agent-retry")
            } else {
                fl!("settings-chat-agent-install")
            };
            let can_click = enabled && !installing;
            let mut btn = ui::button(
                theme,
                format!("chat-agents-install-{}", agent.name()),
                btn_label,
                can_click,
            );
            if can_click {
                let hk = host_key.clone();
                let ep = endpoint_id.to_owned();
                btn = btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.install_chat_agent(hk.clone(), ep.clone(), agent, cx);
                }));
            }
            let mut row = ui::row(
                theme,
                format!("chat-agents-missing-{}", agent.name()),
                agent.display_name(),
            )
            .description(desc)
            .control(btn);
            if index + 1 == count {
                row = row.last();
            }
            card = card.child(row);
        }

        Some(
            div()
                .child(ui::section(
                    theme,
                    &fl!("settings-chat-agents-missing-section"),
                    None,
                ))
                .child(card),
        )
    }
}
