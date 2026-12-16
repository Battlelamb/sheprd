//! Rendering for Settings > MCP (gateway server management and catalog).
use super::{Task, labels, server_target_summary};
use crate::{
    cli::control::McpClient,
    control::protocol::app::McpAction,
    i18n::fl,
    settings_window::{
        SettingsWindow,
        providers::{action_row, clickable_button, feedback_banner, labeled_input},
        ui,
    },
};
use gpui::{prelude::*, *};
use secrecy::SecretString;
use sheprd_mcp::gateway::review::{Action as ReviewAction, Change as ReviewChange};
use sheprd_mcp::gateway::{Auth, Error, PRESETS, PresetKind, Server};
use std::sync::atomic::Ordering;

impl SettingsWindow {
    fn gateway_button(
        &self,
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        clickable_button(
            &self.theme,
            id,
            text,
            !self.gateway.busy,
            cx.listener(move |view, _, _, cx| f(view, cx)),
        )
        .into_any_element()
    }

    pub(in crate::settings_window) fn render_gateway(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let state = &self.gateway;
        let mut installed = ui::SectionCard::new(theme, &fl!("settings-mcp-installed"))
            .debug_selector(|| "mcp-servers".into());
        if let Some(banner) =
            feedback_banner(theme, state.status.as_deref(), state.error.as_deref())
        {
            installed = installed.child(banner)
        }
        if let Some(cancel) = state.cancel.clone() {
            installed = installed.child(clickable_button(
                theme,
                "mcp-cancel",
                fl!("settings-mcp-cancel"),
                true,
                cx.listener(move |_, _, _, _| cancel.store(true, Ordering::Relaxed)),
            ));
        }
        if let Some(item) = &state.phone {
            let yes = item.clone();
            let no = item.clone();
            let summary = match &item.change {
                ReviewChange::Add { .. } => fl!("settings-mcp-phone-add"),
                ReviewChange::Sync { enabled: true, .. } => fl!("settings-mcp-phone-sync"),
                ReviewChange::Sync { enabled: false, .. } => fl!("settings-mcp-phone-pause"),
                ReviewChange::Update { action, .. } => match action {
                    ReviewAction::Approve => fl!("settings-mcp-phone-approve"),
                    ReviewAction::Share => fl!("settings-mcp-phone-share"),
                    ReviewAction::Login => fl!("settings-mcp-phone-login"),
                    ReviewAction::Access { .. } => fl!("settings-mcp-phone-access"),
                },
            };
            installed = installed
                .child(fl!("settings-mcp-phone-review"))
                .child(summary);
            for line in item.description().lines() {
                // Break long untrusted arguments so the complete command is visible.
                for chunk in line.as_bytes().chunks(64) {
                    installed =
                        installed.child(div().child(String::from_utf8_lossy(chunk).into_owned()));
                }
            }
            installed = installed.child(action_row(vec![
                self.gateway_button(
                    "mcp-phone-no",
                    fl!("settings-mcp-decline"),
                    cx,
                    move |v, c| v.gateway_task(Task::Decline(no.clone()), c),
                ),
                self.gateway_button(
                    "mcp-phone-yes",
                    fl!("settings-mcp-accept"),
                    cx,
                    move |v, c| v.gateway_task(Task::Accept(yes.clone()), c),
                ),
            ]));
        }
        if let Some((name, action)) = &state.review {
            let name = name.clone();
            let action = action.clone();
            let label = match &action {
                McpAction::Add { .. } => fl!("settings-mcp-add"),
                McpAction::Enable => fl!("settings-mcp-enable"),
                McpAction::Disable => fl!("settings-mcp-disable"),
                McpAction::Remove => fl!("settings-mcp-remove"),
                McpAction::SignIn => fl!("settings-mcp-in"),
                McpAction::SignOut => fl!("settings-mcp-out"),
                McpAction::Share => fl!("settings-mcp-share"),
            };
            installed = installed
                .child(fl!("settings-mcp-review"))
                .child(self.gateway_button(
                    "mcp-review",
                    format!("{label} · {name}"),
                    cx,
                    move |view, cx| {
                        view.gateway.review = None;
                        if let McpAction::Add { target, args } = &action {
                            let mut s = Server {
                                name: name.clone(),
                                args: args.clone(),
                                ..Server::default()
                            };
                            if target.contains("://") {
                                s.url = Some(target.clone());
                                s.auth = Auth::Oauth
                            } else {
                                s.command = Some(target.clone())
                            }
                            view.fill_gateway(None, s, None, cx);
                        } else if let Ok(r) = view.gateway.settings.find(&name).cloned() {
                            // Only a local review of the complete form can approve
                            // a previously unknown execution target.
                            if !view.gateway.settings.trusted(&r) {
                                view.fill_gateway(Some(r.clone()), r.server.clone(), None, cx);
                                return;
                            }
                            match action {
                                McpAction::Enable | McpAction::Disable | McpAction::Share => {
                                    let mut next = r.clone();
                                    if matches!(action, McpAction::Share) {
                                        next.shared = true;
                                    } else {
                                        next.server.enabled = matches!(action, McpAction::Enable);
                                    }
                                    view.gateway_task(Task::Put(Some(r), Box::new(next)), cx);
                                }
                                McpAction::SignIn if r.server.auth == Auth::Oauth => {
                                    view.gateway_task(Task::Login(r), cx)
                                }
                                McpAction::SignOut => view.gateway_task(Task::Forget(r), cx),
                                McpAction::Remove => {
                                    view.gateway.confirm = Some(r);
                                    cx.notify();
                                }
                                _ => view.fill_gateway(Some(r.clone()), r.server.clone(), None, cx),
                            }
                        } else {
                            view.gateway.error = Some(Error::Changed.to_string());
                            cx.notify();
                        }
                    },
                ));
        }
        if state.settings.active().next().is_none() {
            installed = installed.child(fl!("settings-mcp-empty"))
        }
        for r in state.settings.active() {
            let server = &r.server;
            let trusted = state.settings.trusted(r);
            let signed = state.signed.contains(&server.name);
            let status = if !trusted {
                fl!("settings-mcp-untrusted")
            } else if !server.enabled {
                fl!("settings-mcp-off")
            } else if !server.requires_secret() {
                fl!("settings-mcp-ready")
            } else if signed {
                fl!("settings-mcp-signed")
            } else if server.auth == Auth::Oauth && r.shared && r.home != state.settings.member {
                fl!("settings-mcp-waiting")
            } else {
                fl!("settings-mcp-needed")
            };
            let mut details = format!("{} · {status}", server.name);
            if let Some(policy) = state.settings.policies.get(&r.id) {
                if !policy.future || !policy.folders.is_empty() {
                    details.push_str(" · ");
                    details.push_str(&fl!("settings-mcp-local-folders"));
                }
                if policy.separate {
                    details.push_str(" · ");
                    details.push_str(&fl!("settings-mcp-separate-sessions"));
                }
            }
            if let Some(count) = state.connections.local.get(&server.name) {
                details.push_str(" · ");
                details.push_str(&fl!("settings-mcp-connected", count = count.to_string()));
            }
            if r.shared
                && let Ok(key) = r.key()
                && let Some(peers) = state.connections.peers.get(&key)
            {
                details.push_str(" · ");
                details.push_str(&fl!("settings-mcp-hosts", hosts = peers.join(", ")));
            }
            let mut buttons = vec![];
            let id = r.id;
            let item = r.clone();
            buttons.push(self.gateway_button(
                format!("mcp-edit-{id}"),
                fl!("settings-mcp-edit"),
                cx,
                move |v, c| v.fill_gateway(Some(item.clone()), item.server.clone(), None, c),
            ));
            if trusted {
                if server.enabled {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-probe-{id}"),
                        fl!("settings-mcp-probe"),
                        cx,
                        move |v, c| v.gateway_task(Task::Probe(item.clone()), c),
                    ));
                }
                let item = r.clone();
                buttons.push(self.gateway_button(
                    format!("mcp-enable-{id}"),
                    if server.enabled {
                        fl!("settings-mcp-disable")
                    } else {
                        fl!("settings-mcp-enable")
                    },
                    cx,
                    move |v, c| v.gateway_toggle_enabled(item.clone(), c),
                ));
                if server.auth == Auth::Oauth {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-in-{id}"),
                        if r.shared && r.home != state.settings.member {
                            fl!("settings-mcp-move")
                        } else {
                            fl!("settings-mcp-in")
                        },
                        cx,
                        move |v, c| v.gateway_task(Task::Login(item.clone()), c),
                    ));
                }
                if signed {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-out-{id}"),
                        fl!("settings-mcp-out"),
                        cx,
                        move |v, c| v.gateway_task(Task::Forget(item.clone()), c),
                    ));
                }
                if state.settings.sync && !state.settings.member.is_empty() && !r.shared {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-share-{id}"),
                        fl!("settings-mcp-share"),
                        cx,
                        move |v, c| {
                            let mut new = item.clone();
                            new.shared = true;
                            v.gateway_task(Task::Put(Some(item.clone()), Box::new(new)), c)
                        },
                    ));
                }
            }
            let item = r.clone();
            let confirm = state.confirm.as_ref() == Some(r);
            buttons.push(self.gateway_button(
                format!("mcp-remove-{id}"),
                if confirm {
                    fl!("settings-mcp-confirm")
                } else {
                    fl!("settings-mcp-remove")
                },
                cx,
                move |v, c| v.gateway_request_remove(item.clone(), c),
            ));
            installed = installed.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(details)
                    .child(
                        div()
                            .text_color(rgb(theme.muted))
                            .child(server_target_summary(server)),
                    )
                    .child(action_row(buttons)),
            );
        }
        installed = installed
            .child(action_row(vec![
                self.gateway_button("mcp-refresh", fl!("settings-mcp-refresh"), cx, |v, c| {
                    v.gateway_task(Task::Load, c)
                }),
                self.gateway_button(
                    "mcp-sync",
                    if state.settings.sync {
                        fl!("settings-mcp-stop")
                    } else {
                        fl!("settings-mcp-sync")
                    },
                    cx,
                    |v, c| v.gateway_task(Task::Sync, c),
                ),
            ]))
            .child(fl!("settings-mcp-sync-note"));

        let mut add = ui::SectionCard::new(theme, &fl!("settings-mcp-add"));
        let mut catalog = Vec::new();
        let mut query = String::new();
        if let Some(search) = state.fields.get(7) {
            query = search.read(cx).text().trim().to_ascii_lowercase();
            add = add.child(labeled_input(
                theme,
                fl!("settings-mcp-search"),
                None,
                search.clone(),
            ));
        }
        for &preset in PRESETS {
            if !preset.matches_query(&query) {
                continue;
            }
            let kind_tag = match preset.kind {
                PresetKind::Http { .. } => fl!("settings-mcp-preset-http"),
                PresetKind::Command { .. } => fl!("settings-mcp-preset-command"),
            };
            let installed_marker = if self.gateway_preset_record(preset).is_some() {
                "✓ "
            } else {
                ""
            };
            catalog.push(self.gateway_button(
                format!("mcp-preset-{}", preset.id),
                format!("{installed_marker}{} · {kind_tag}", preset.name),
                cx,
                move |v, c| v.fill_gateway(None, preset.to_server(), Some(preset), c),
            ));
        }
        catalog.push(
            self.gateway_button("mcp-import", fl!("settings-mcp-import"), cx, |v, c| {
                v.gateway_task(Task::Import, c)
            }),
        );
        for (index, s) in state.imports.iter().cloned().enumerate() {
            if !s.name.to_ascii_lowercase().contains(&query) {
                continue;
            }
            catalog.push(self.gateway_button(
                format!("mcp-import-{index}"),
                s.name.clone(),
                cx,
                move |v, c| v.fill_gateway(None, s.clone(), None, c),
            ));
        }
        add = add
            .child(fl!("settings-mcp-recommended"))
            .child(action_row(catalog));

        if let Some(preset) = state.selected_preset {
            let mut links = Vec::new();
            if let Some(install_url) = preset.install_url {
                links.push(
                    clickable_button(
                        theme,
                        format!("mcp-preset-install-{}", preset.id),
                        fl!("settings-browser-mcp-install-extension"),
                        true,
                        cx.listener(move |_, _, _, cx| cx.open_url(install_url)),
                    )
                    .into_any_element(),
                );
            }
            let docs_url = preset.docs_url;
            links.push(
                clickable_button(
                    theme,
                    format!("mcp-preset-docs-{}", preset.id),
                    fl!("settings-browser-mcp-docs"),
                    true,
                    cx.listener(move |_, _, _, cx| cx.open_url(docs_url)),
                )
                .into_any_element(),
            );
            if preset.command_name() == Some("npx")
                && state.npx_available == Some(false)
                && let Some(runtime_url) = preset.runtime_url
            {
                add = add.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.ink(0xe3b341)))
                        .child(fl!("settings-browser-mcp-npx-missing")),
                );
                links.push(
                    clickable_button(
                        theme,
                        "mcp-preset-install-node",
                        fl!("settings-browser-mcp-install-node"),
                        true,
                        cx.listener(move |_, _, _, cx| cx.open_url(runtime_url)),
                    )
                    .into_any_element(),
                );
            }
            add = add.child(action_row(links));
        }

        for (field, label) in state.fields.iter().zip(labels()).take(6) {
            add = add.child(labeled_input(theme, label, None, field.clone()));
        }
        if let Some(record) = &state.editing
            && !record.server.env.is_empty()
        {
            add = add.child(format!("env = {:?}", record.server.env));
        }
        let mut auth = vec![];
        for (kind, name) in [
            (Auth::Oauth, "OAuth".to_owned()),
            (Auth::Bearer, fl!("settings-mcp-bearer")),
            (Auth::Header, fl!("settings-mcp-header-auth")),
            (Auth::None, fl!("settings-mcp-no-auth")),
        ] {
            auth.push(self.gateway_button(
                format!("mcp-auth-{name}"),
                if state.auth == kind {
                    format!("✓ {name}")
                } else {
                    name
                },
                cx,
                move |v, c| {
                    v.gateway.auth = kind;
                    c.notify()
                },
            ));
        }
        auth.push(self.gateway_button(
            "mcp-workspace",
            if state.workspace {
                fl!("settings-mcp-home")
            } else {
                fl!("settings-mcp-workspace")
            },
            cx,
            |v, c| {
                v.gateway.workspace = !v.gateway.workspace;
                c.notify()
            },
        ));
        add = add.child(action_row(auth));
        let mut save = vec![
            self.gateway_button(
                "mcp-save",
                if state
                    .editing
                    .as_ref()
                    .is_some_and(|r| !state.settings.trusted(r))
                {
                    fl!("settings-mcp-approve")
                } else {
                    fl!("settings-mcp-save")
                },
                cx,
                Self::gateway_save,
            ),
        ];
        if state.editing.is_some() || state.selected_preset.is_some() {
            save.push(
                self.gateway_button("mcp-reset", fl!("settings-mcp-cancel"), cx, |v, c| {
                    v.fill_gateway(
                        None,
                        Server {
                            auth: Auth::Oauth,
                            ..Server::default()
                        },
                        None,
                        c,
                    )
                }),
            );
        }
        add = add.child(action_row(save));
        if let Some(r) = state.editing.clone().filter(|r| {
            state.settings.trusted(r) && r.server.requires_secret() && r.server.auth != Auth::Oauth
        }) && let Some(secret) = state.fields.get(6)
        {
            add = add
                .child(labeled_input(
                    theme,
                    fl!("settings-mcp-secret"),
                    None,
                    secret.clone(),
                ))
                .child(self.gateway_button(
                    "mcp-token",
                    fl!("settings-mcp-in"),
                    cx,
                    move |v, c| {
                        if v.gateway_server(c).as_ref() != Some(&r.server) {
                            v.gateway.error = Some(Error::Changed.to_string());
                            c.notify();
                            return;
                        }
                        let secret = SecretString::from(
                            v.gateway.fields[6].read(c).text().trim().to_owned(),
                        );
                        v.gateway_task(Task::Secret(r.clone(), secret), c)
                    },
                ));
        }
        let clients = McpClient::ALL
            .iter()
            .copied()
            .map(|client| {
                self.gateway_button(
                    format!("mcp-copy-{}", client.key()),
                    client.key(),
                    cx,
                    move |v, c| v.gateway_task(Task::Copy(client), c),
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(installed)
            .child(add)
            .child(
                ui::SectionCard::new(theme, &fl!("settings-mcp-copy")).child(action_row(clients)),
            )
    }
}
