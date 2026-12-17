//! Multi-host chat agent filtering and capability summary in Settings > Chat,
//! backed by each host's `sheprd-acp agents --json` inventory.
// i18n: migrated

use super::super::{SettingsWindow, on_value, ui};
use crate::settings_window::inputs::DropdownField;
use crate::{
    config::{ChatAgents, PiProgram, chat::host_key, preferences::Preference},
    i18n::fl,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{Agent, AgentInfo, HostAgents};

/// Maximum number of model or mode names shown inline on one agent row.
const MAX_PREVIEW_NAMES: usize = 4;

#[derive(Default, PartialEq, Eq)]
struct ChatAgentsSnapshot {
    revision: u64,
    cli_update_revision: u64,
    active_host: Option<String>,
    hosts: Vec<(Option<String>, String, bool)>,
}

/// State owned by [`SettingsWindow`] for the multi-host Agents card.
#[derive(Default)]
pub(in crate::settings_window) struct ChatAgentsState {
    /// Explicitly picked host in the Agents card:
    /// - `None`: follow the main window's selected endpoint (or Local).
    /// - `Some(None)`: Local (`[chat] agents`).
    /// - `Some(Some(key))`: a remote host (`[chat.host_agents]`).
    selected: Option<Option<String>>,
    /// Last main-window state observed by Settings > Chat > Agents so host
    /// switches, endpoint changes, and probe updates all trigger a redraw.
    seen: Option<ChatAgentsSnapshot>,
    /// Per-host missing-agent installer and inline sign-in panel state.
    pub(super) manage: super::agent_manage::AgentManageState,
}

struct ChatHost {
    key: Option<String>,
    label: String,
    endpoint_id: Option<String>,
    inventory: Option<HostAgents>,
    probing: bool,
}

/// Concise capability summary for an installed agent from `sheprd-acp agents --json`.
pub(crate) fn agent_summary(info: &AgentInfo) -> String {
    let mut parts = Vec::new();
    let choices = info.model_choices();
    if choices.len() == 1 {
        parts.push(fl!(
            "settings-chat-agent-model-single",
            model = choices[0].name.as_str()
        ));
    } else if choices.len() > 1 {
        let active = info
            .current_model()
            .unwrap_or_else(|| choices[0].name.clone());
        let mut names: Vec<&str> = Vec::with_capacity(MAX_PREVIEW_NAMES);
        if let Some(found) = choices.iter().find(|choice| choice.name == active) {
            names.push(found.name.as_str());
        }
        for choice in choices {
            if names.len() >= MAX_PREVIEW_NAMES {
                break;
            }
            if !names.contains(&choice.name.as_str()) {
                names.push(choice.name.as_str());
            }
        }
        let mut preview = names.join(", ");
        if choices.len() > names.len() {
            let extra = choices.len() - names.len();
            preview.push_str(", ");
            preview.push_str(&fl!("settings-chat-agent-models-more", count = extra));
        }
        parts.push(fl!(
            "settings-chat-agent-models",
            active = active,
            count = choices.len(),
            models = preview
        ));
    }
    if let Some(thinking) = info.thought_level_option() {
        let level = info.active_choice_name(thinking);
        if !level.is_empty() {
            parts.push(fl!("settings-chat-agent-thinking", level = level));
        }
    }
    let modes = info.mode_names();
    if !modes.is_empty() {
        let preview: Vec<&str> = modes.iter().copied().take(MAX_PREVIEW_NAMES).collect();
        let mut joined = preview.join(", ");
        if modes.len() > preview.len() {
            let extra = modes.len() - preview.len();
            joined.push_str(", ");
            joined.push_str(&fl!("settings-chat-agent-models-more", count = extra));
        }
        parts.push(fl!("settings-chat-agent-modes", modes = joined));
    }
    if parts.is_empty() {
        fl!("settings-chat-agent-installed-unopened")
    } else {
        parts.join(" · ")
    }
}

/// Readable display name for an offline `[chat.host_agents]` key.
fn offline_host_label(key: &str) -> String {
    key.strip_prefix("ssh:")
        .or_else(|| key.strip_prefix("wsl:"))
        .unwrap_or(key)
        .to_owned()
}

impl SettingsWindow {
    fn chat_agents_snapshot(source: &crate::SheprdWindow, cx: &App) -> ChatAgentsSnapshot {
        let active_host = source
            .endpoints
            .get(source.selected_endpoint)
            .and_then(|endpoint| host_key(&endpoint.connection.target));
        let mut hosts = Vec::with_capacity(source.endpoints.len());
        for endpoint in &source.endpoints {
            let key = host_key(&endpoint.connection.target);
            if hosts.iter().any(|(known, _, _)| *known == key) {
                continue;
            }
            let probing = source.chats.agents.is_probing(&endpoint.id);
            hosts.push((key, endpoint.label.clone(), probing));
        }
        ChatAgentsSnapshot {
            revision: source.chats.agents.revision(),
            cli_update_revision: crate::cli_updater::CliUpdater::revision(cx),
            active_host,
            hosts,
        }
    }

    /// Probes the selected host when opening Settings > Chat if its inventory
    /// has not been loaded yet.
    pub(in crate::settings_window) fn open_chat_agents(&mut self, cx: &mut Context<Self>) {
        let (hosts, selected_index) = self.chat_agent_hosts(cx);
        let selected = &hosts[selected_index];
        if let Some(source) = self.source.upgrade() {
            if selected.inventory.is_none()
                && let Some(endpoint_id) = selected.endpoint_id.clone()
            {
                source.update(cx, |window, cx| {
                    window.probe_chat_agents_for(&endpoint_id, false, cx);
                });
            }
            self.chat_agents.seen = Some(Self::chat_agents_snapshot(source.read(cx), cx));
        }
    }

    /// Redraws Settings > Chat whenever the main window's active host, host
    /// list, `sheprd-acp` probe state, or local CLI updater state changes.
    pub(in crate::settings_window) fn sync_chat_agents(
        &mut self,
        source: &Entity<crate::SheprdWindow>,
        cx: &mut Context<Self>,
    ) {
        let snapshot = Self::chat_agents_snapshot(source.read(cx), cx);
        if self.chat_agents.seen.as_ref() != Some(&snapshot) {
            self.chat_agents.seen = Some(snapshot);
            cx.notify();
        }
    }

    /// Hosts offered in Settings > Chat > Agents: this computer first, then
    /// each remote endpoint (deduplicated by machine route), then any offline
    /// hosts that have saved entries in `[chat.host_agents]`.
    fn chat_agent_hosts(&self, cx: &App) -> (Vec<ChatHost>, usize) {
        let mut hosts = Vec::new();
        let mut active_key: Option<String> = None;

        if let Some(source) = self.source.upgrade() {
            let source = source.read(cx);
            if let Some(selected) = source.endpoints.get(source.selected_endpoint) {
                active_key = host_key(&selected.connection.target);
            }
            let local_ep = source
                .endpoints
                .iter()
                .find(|endpoint| !endpoint.connection.target.is_remote());
            hosts.push(ChatHost {
                key: None,
                label: fl!("settings-chat-agents-local"),
                endpoint_id: local_ep.map(|endpoint| endpoint.id.clone()),
                inventory: local_ep.and_then(|endpoint| {
                    source
                        .chats
                        .agents
                        .inventory_for(&endpoint.id, &endpoint.connection.target)
                        .cloned()
                }),
                probing: local_ep
                    .is_some_and(|endpoint| source.chats.agents.is_probing(&endpoint.id)),
            });
            for endpoint in &source.endpoints {
                let Some(key) = host_key(&endpoint.connection.target) else {
                    continue;
                };
                if hosts
                    .iter()
                    .any(|known| known.key.as_deref() == Some(key.as_str()))
                {
                    continue;
                }
                hosts.push(ChatHost {
                    key: Some(key),
                    label: endpoint.label.clone(),
                    endpoint_id: Some(endpoint.id.clone()),
                    inventory: source
                        .chats
                        .agents
                        .inventory_for(&endpoint.id, &endpoint.connection.target)
                        .cloned(),
                    probing: source.chats.agents.is_probing(&endpoint.id),
                });
            }
        } else {
            hosts.push(ChatHost {
                key: None,
                label: fl!("settings-chat-agents-local"),
                endpoint_id: None,
                inventory: None,
                probing: false,
            });
        }

        for key in self.config.chat.host_agents.keys() {
            if !hosts
                .iter()
                .any(|known| known.key.as_deref() == Some(key.as_str()))
            {
                hosts.push(ChatHost {
                    key: Some(key.clone()),
                    label: offline_host_label(key),
                    endpoint_id: None,
                    inventory: None,
                    probing: false,
                });
            }
        }

        let selected_index = self
            .chat_agents
            .selected
            .as_ref()
            .and_then(|picked| {
                hosts
                    .iter()
                    .position(|host| host.key.as_deref() == picked.as_deref())
            })
            .or_else(|| {
                hosts
                    .iter()
                    .position(|host| host.key.as_deref() == active_key.as_deref())
            })
            .unwrap_or(0);

        (hosts, selected_index)
    }

    fn select_chat_agents_host(
        &mut self,
        key: Option<String>,
        endpoint_id: Option<String>,
        needs_probe: bool,
        cx: &mut Context<Self>,
    ) {
        self.chat_agents.selected = Some(key);
        if needs_probe
            && let Some(endpoint_id) = endpoint_id
            && let Some(source) = self.source.upgrade()
        {
            source.update(cx, |window, cx| {
                window.probe_chat_agents_for(&endpoint_id, false, cx);
            });
        }
        cx.notify();
    }

    fn refresh_chat_agents_host(&mut self, endpoint_id: String, cx: &mut Context<Self>) {
        if let Some(source) = self.source.upgrade() {
            source.update(cx, |window, cx| {
                window.probe_chat_agents_for(&endpoint_id, true, cx);
            });
        }
        cx.notify();
    }

    /// Multi-host Agents card: host switcher when remote hosts exist, Refresh
    /// button, and per-agent switches enriched with `sheprd-acp agents --json`
    /// models, thinking levels, and modes.
    pub(super) fn chat_agent_controls(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let (hosts, selected_index) = self.chat_agent_hosts(cx);
        let selected = &hosts[selected_index];
        let allowed = self.config.chat.agents_for_host(selected.key.as_deref());

        let mut header = ui::row(theme, "chat-agents", fl!("settings-chat-agents"))
            .description(fl!("settings-chat-agents-description"));
        let show_local_update_all =
            selected.key.is_none() && crate::cli_updater::CliUpdater::snapshot(cx).installed;
        if selected.endpoint_id.is_some() || show_local_update_all {
            let mut controls = div().flex().items_center().gap(px(8.));
            if show_local_update_all {
                let updating_all = crate::cli_updater::CliUpdater::is_running(cx);
                let can_update = enabled && !updating_all;
                let update_label = if updating_all {
                    fl!("settings-chat-agents-updating-all")
                } else {
                    fl!("settings-chat-agents-update-all")
                };
                let mut update_button =
                    ui::button(theme, "chat-agents-update-all", update_label, can_update);
                if can_update {
                    update_button = update_button.on_click(cx.listener(|this, _, _, cx| {
                        this.update_all_local_chat_agents(cx);
                    }));
                }
                controls = controls.child(update_button);
            }
            if let Some(endpoint_id) = selected.endpoint_id.clone() {
                let can_refresh = enabled && !selected.probing;
                let label = if selected.probing {
                    fl!("settings-chat-agents-refreshing")
                } else {
                    fl!("settings-chat-agents-refresh")
                };
                let mut button = ui::button(theme, "chat-agents-refresh", label, can_refresh);
                if can_refresh {
                    button = button.on_click(cx.listener(move |this, _, _, cx| {
                        this.refresh_chat_agents_host(endpoint_id.clone(), cx);
                    }));
                }
                controls = controls.child(button);
            }
            header = header.control(controls);
        }

        let mut card = ui::card(theme).child(header);

        if hosts.len() > 1 {
            let options: Vec<(usize, String)> = hosts
                .iter()
                .enumerate()
                .map(|(index, host)| (index, host.label.clone()))
                .collect();
            let targets: Vec<(Option<String>, Option<String>, bool)> = hosts
                .iter()
                .map(|host| {
                    (
                        host.key.clone(),
                        host.endpoint_id.clone(),
                        host.inventory.is_none(),
                    )
                })
                .collect();
            card = card.child(
                ui::row(theme, "chat-agents-host", fl!("settings-chat-agents-host"))
                    .stacked()
                    .control(ui::segmented(
                        theme,
                        "chat-agents-host-control",
                        &options,
                        Some(selected_index),
                        enabled,
                        on_value(cx, move |this, index: usize, _, cx| {
                            if let Some((key, endpoint_id, needs_probe)) = targets.get(index) {
                                this.select_chat_agents_host(
                                    key.clone(),
                                    endpoint_id.clone(),
                                    *needs_probe,
                                    cx,
                                );
                            }
                        }),
                    )),
            );
        }

        let mut installed_for_missing: Option<Vec<Agent>> = None;
        match &selected.inventory {
            Some(inventory) if !inventory.agents.is_empty() => {
                let installed: Vec<Agent> = inventory.agent_list();
                let count = inventory.agents.len();
                for (index, info) in inventory.agents.iter().enumerate() {
                    let last = index + 1 == count;
                    let pi = info.agent == Agent::Pi;
                    let row = self.chat_agent_row(
                        info.agent,
                        Some(agent_summary(info)),
                        &installed,
                        allowed,
                        selected.key.clone(),
                        selected.label.clone(),
                        selected.endpoint_id.clone(),
                        enabled,
                        last && !pi,
                        cx,
                    );
                    card = card.child(row);
                    if pi {
                        card = card.child(self.chat_pi_program_row(
                            enabled,
                            allowed.allows(Agent::Pi),
                            last,
                            cx,
                        ));
                    }
                }
                installed_for_missing = Some(installed);
            }
            Some(_) => {
                installed_for_missing = Some(Vec::new());
                card = card.child(
                    ui::row(
                        theme,
                        "chat-agents-empty",
                        fl!("settings-chat-agents-empty", host = selected.label.as_str()),
                    )
                    .last(),
                );
            }
            None if selected.key.is_some() && selected.probing => {
                card = card.child(
                    ui::row(
                        theme,
                        "chat-agents-loading",
                        fl!(
                            "settings-chat-agents-loading",
                            host = selected.label.as_str()
                        ),
                    )
                    .last(),
                );
            }
            None if selected.key.is_some()
                && selected.endpoint_id.is_some()
                && *allowed == ChatAgents::All =>
            {
                card = card.child(
                    ui::row(
                        theme,
                        "chat-agents-unprobed",
                        fl!(
                            "settings-chat-agents-unprobed",
                            host = selected.label.as_str()
                        ),
                    )
                    .last(),
                );
            }
            None => {
                let count = Agent::ALL.len();
                for (index, &agent) in Agent::ALL.iter().enumerate() {
                    let last = index + 1 == count;
                    let row = self.chat_agent_row(
                        agent,
                        None,
                        Agent::ALL,
                        allowed,
                        selected.key.clone(),
                        selected.label.clone(),
                        selected.endpoint_id.clone(),
                        enabled,
                        last && agent != Agent::Pi,
                        cx,
                    );
                    card = card.child(row);
                    if agent == Agent::Pi {
                        card = card.child(self.chat_pi_program_row(
                            enabled,
                            allowed.allows(Agent::Pi),
                            last,
                            cx,
                        ));
                    }
                }
            }
        }

        let mut container = div()
            .child(ui::section(
                theme,
                &fl!("settings-chat-section-agents"),
                None,
            ))
            .child(card);

        if let Some(auth_panel) = self.render_chat_agent_auth_panel(selected.key.as_deref(), cx) {
            container = container.child(auth_panel);
        }

        if let (Some(installed), Some(endpoint_id)) = (
            installed_for_missing.as_deref(),
            selected.endpoint_id.as_deref(),
        ) && let Some(missing_card) = self.render_missing_chat_agents_card(
            selected.key.clone(),
            &selected.label,
            endpoint_id,
            installed,
            enabled,
            cx,
        ) {
            container = container.child(missing_card);
        }

        container
    }

    #[allow(clippy::too_many_arguments)]
    fn chat_agent_row(
        &self,
        agent: Agent,
        description: Option<String>,
        universe: &[Agent],
        allowed: &ChatAgents,
        host_key: Option<String>,
        host_label: String,
        endpoint_id: Option<String>,
        enabled: bool,
        last: bool,
        cx: &mut Context<Self>,
    ) -> ui::Row {
        let theme = &self.theme;
        let on = allowed.allows(agent);
        let next = allowed.toggled_among(agent, universe);
        let can = enabled && next != *allowed;
        let mut switch = ui::toggle(
            theme,
            format!("chat-agents-{}-toggle", agent.name()),
            on,
            can,
        );
        if can {
            let preference = match host_key.clone() {
                None => Preference::ChatAgents(next),
                Some(host) => Preference::ChatHostAgents { host, agents: next },
            };
            switch = switch.on_click(
                cx.listener(move |this, _, _, cx| this.save_preference(preference.clone(), cx)),
            );
        }
        let (update_note, is_updating, update_failed) =
            self.chat_agent_update_status(host_key.as_deref(), agent, cx);
        let full_description = match (description, update_note) {
            (Some(base), Some(note)) => Some(format!("{base} · {note}")),
            (Some(base), None) => Some(base),
            (None, Some(note)) => Some(note),
            (None, None) => None,
        };
        let mut row = ui::row(
            theme,
            format!("chat-agents-{}", agent.name()),
            agent.display_name(),
        );
        if let Some(description) = full_description {
            row = row.description(description);
        }
        if last {
            row = row.last();
        }
        if let Some(endpoint_id) = endpoint_id {
            let mut controls = div().flex().items_center().gap(px(8.));
            let local_updater_available =
                host_key.is_some() || crate::cli_updater::CliUpdater::snapshot(cx).installed;
            if local_updater_available {
                let local_busy =
                    host_key.is_none() && crate::cli_updater::CliUpdater::is_running(cx);
                let can_update = enabled && !is_updating && !local_busy;
                let update_label = if is_updating {
                    fl!("settings-chat-agent-updating")
                } else if update_failed {
                    fl!("settings-chat-agent-retry")
                } else {
                    fl!("settings-chat-agent-update")
                };
                let mut update_btn = ui::button(
                    theme,
                    format!("chat-agents-{}-update", agent.name()),
                    update_label,
                    can_update,
                );
                if can_update {
                    let hk = host_key.clone();
                    let ep = endpoint_id.clone();
                    update_btn = update_btn.on_click(cx.listener(move |this, _, _, cx| {
                        this.update_chat_agent(hk.clone(), ep.clone(), agent, cx);
                    }));
                }
                controls = controls.child(update_btn);
            }
            if !sheprd_client::agent_manage::auth::methods_for(agent).is_empty() {
                let mut sign_in = ui::button(
                    theme,
                    format!("chat-agents-{}-sign-in", agent.name()),
                    fl!("settings-chat-agent-sign-in"),
                    enabled,
                );
                if enabled {
                    let hk = host_key;
                    let hl = host_label;
                    sign_in = sign_in.on_click(cx.listener(move |this, _, _, cx| {
                        this.open_chat_agent_auth(
                            hk.clone(),
                            hl.clone(),
                            endpoint_id.clone(),
                            agent,
                            cx,
                        );
                    }));
                }
                controls = controls.child(sign_in);
            }
            return row.control(controls.child(switch));
        }
        row.switch(switch)
    }

    /// Whether the Pi program picker's row is on: the Pi agent must be
    /// allowed for the host the Agents section shows. A pick re-checks this
    /// before saving, because an open list can outlive the row a toggle
    /// disables or removes.
    pub(in crate::settings_window) fn chat_pi_program_on(&self, cx: &App) -> bool {
        let (hosts, selected_index) = self.chat_agent_hosts(cx);
        hosts.get(selected_index).is_some_and(|host| {
            self.config
                .chat
                .agents_for_host(host.key.as_deref())
                .allows(Agent::Pi)
        })
    }

    /// Which pi-family program Pi chats start, directly under the Pi
    /// agent's switch: every chat this window starts carries the choice
    /// in its environment, and the row dims while Pi itself is off.
    fn chat_pi_program_row(
        &self,
        enabled: bool,
        pi_on: bool,
        last: bool,
        cx: &mut Context<Self>,
    ) -> ui::Row {
        const FIELD: DropdownField = DropdownField::PiProgram;
        let choices = PiProgram::ALL;
        let selected = choices
            .iter()
            .position(|choice| *choice == self.config.chat.pi_program)
            .unwrap_or(0);
        let options: Vec<SharedString> = choices
            .iter()
            .map(|choice| SharedString::from(choice.label()))
            .collect();
        let mut row = self.dropdown_row(
            cx,
            FIELD,
            "chat-pi-program",
            fl!("settings-chat-pi-program"),
            fl!("settings-chat-pi-program-description"),
            options,
            selected,
            enabled && pi_on,
        );
        if !pi_on {
            row = row.disabled(fl!("settings-chat-pi-program-off"));
        }
        if last {
            row = row.last();
        }
        row
    }
}
