//! Browser: built-in link handling, Sheprd's browser skill, and browser
//! automation MCP servers (Playwright MCP and Browser MCP) backed by the
//! shared MCP gateway.
// i18n: migrated
use super::{SettingsWindow, on_value, ui};
use crate::{
    agent_skill::{AgentSkill, Choice},
    config::{LinkTarget, preferences::Preference},
    i18n::fl,
};
#[cfg(feature = "mcp")]
use crate::{
    direction::Logical,
    settings_window::providers::{action_row, clickable_button, feedback_banner},
};
use gpui::{prelude::*, *};
#[cfg(feature = "mcp")]
use sheprd_mcp::gateway::{BROWSER_MCP, BROWSER_PRESETS, PLAYWRIGHT, Preset};

impl SettingsWindow {
    pub(in crate::settings_window) fn render_browser(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let installed = AgentSkill::choice(cx) == Some(Choice::Installed);
        let (skill_id, skill_label, choice) = if installed {
            (
                "browser-skill-remove",
                fl!("settings-general-browser-skill-remove"),
                Choice::Declined,
            )
        } else {
            (
                "browser-skill-install",
                fl!("settings-general-browser-skill-install"),
                Choice::Installed,
            )
        };

        let link_options = [
            (LinkTarget::System, fl!("settings-browser-links-system")),
            (LinkTarget::BrowserTab, fl!("settings-browser-links-tab")),
        ];
        let builtin_card = ui::card(theme)
            .child(
                ui::row(
                    theme,
                    "browser-open-links",
                    fl!("settings-browser-open-links"),
                )
                .description(fl!("settings-browser-open-links-description"))
                .control(ui::segmented(
                    theme,
                    "browser-open-links-choice",
                    &link_options,
                    Some(self.config.open_links_in),
                    !self.busy(),
                    on_value(cx, |this, target, _, cx| {
                        this.save_preference(Preference::OpenLinksIn(target), cx);
                    }),
                )),
            )
            .child(
                ui::row(
                    theme,
                    "browser-skill",
                    fl!("settings-general-browser-skill"),
                )
                .description(if installed {
                    fl!("settings-general-browser-skill-description")
                } else {
                    fl!("settings-general-browser-skill-missing")
                })
                .last()
                .control(
                    ui::button(theme, skill_id, skill_label, !self.busy()).when(
                        !self.busy(),
                        |btn| {
                            btn.on_click(
                                cx.listener(move |this, _, _, cx| this.save_skill(choice, cx)),
                            )
                        },
                    ),
                ),
            );

        let page = div()
            .flex()
            .flex_col()
            .child(ui::section(
                theme,
                &fl!("settings-browser-section-builtin"),
                None,
            ))
            .child(builtin_card);

        #[cfg(feature = "mcp")]
        let page = page.child(self.render_browser_mcp(cx));

        page
    }

    #[cfg(feature = "mcp")]
    fn render_browser_mcp(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let state = &self.gateway;

        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(ui::section(
                theme,
                &fl!("settings-browser-section-mcp"),
                None,
            ))
            .child(
                div()
                    .px(px(4.))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(theme.subtext()))
                    .child(fl!("settings-browser-mcp-lead")),
            );

        if let Some(banner) =
            feedback_banner(theme, state.status.as_deref(), state.error.as_deref())
        {
            section = section.child(banner);
        }

        if state.npx_available == Some(false) {
            section = section.child(
                ui::card(theme)
                    .py(px(10.))
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme.ink(0xe3b341)))
                            .child(fl!("settings-browser-mcp-npx-missing")),
                    )
                    .child(action_row(vec![
                        clickable_button(
                            theme,
                            "browser-mcp-install-node",
                            fl!("settings-browser-mcp-install-node"),
                            true,
                            cx.listener(|_, _, _, cx| cx.open_url("https://nodejs.org/")),
                        )
                        .into_any_element(),
                    ])),
            );
        }

        for &preset in BROWSER_PRESETS {
            section = section.child(self.render_browser_preset_card(preset, cx));
        }

        section
    }

    #[cfg(feature = "mcp")]
    fn render_browser_preset_card(&self, preset: Preset, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let state = &self.gateway;
        let existing = self.gateway_preset_record(preset);
        let row_id = format!("browser-mcp-{}", preset.id);

        let (description, setup_hint) = if preset == PLAYWRIGHT {
            (
                fl!("settings-browser-mcp-playwright-description"),
                Some(fl!("settings-browser-mcp-playwright-note")),
            )
        } else if preset == BROWSER_MCP {
            (
                fl!("settings-browser-mcp-browsermcp-description"),
                Some(fl!("settings-browser-mcp-browsermcp-note")),
            )
        } else {
            (preset.target_display(), None)
        };

        let status = match existing {
            None => fl!("settings-browser-mcp-not-added"),
            Some(record) => {
                let trusted = state.settings.trusted(record);
                let mut text = if !trusted {
                    fl!("settings-mcp-untrusted")
                } else if record.server.enabled {
                    fl!("settings-mcp-ready")
                } else {
                    fl!("settings-mcp-off")
                };
                if let Some(count) = state.connections.local.get(&record.server.name) {
                    text.push_str(" · ");
                    text.push_str(&fl!("settings-mcp-connected", count = count.to_string()));
                }
                text
            }
        };

        let command_preview = existing
            .map(|r| crate::settings_window::gateway::server_target_summary(&r.server))
            .unwrap_or_else(|| {
                let mut preview = preset.target_display();
                if preset == PLAYWRIGHT && state.playwright_headless {
                    preview.push_str(" --headless");
                }
                preview
            });

        let mut buttons: Vec<AnyElement> = Vec::new();
        match existing {
            None => {
                let headless = preset == PLAYWRIGHT && state.playwright_headless;
                buttons.push(
                    clickable_button(
                        theme,
                        format!("browser-mcp-add-{}", preset.id),
                        fl!("settings-browser-mcp-add"),
                        !state.busy,
                        cx.listener(move |this, _, _, cx| {
                            this.gateway_add_preset(preset, headless, cx);
                        }),
                    )
                    .into_any_element(),
                );
            }
            Some(record) => {
                let trusted = state.settings.trusted(record);
                if trusted {
                    if record.server.enabled {
                        let item = record.clone();
                        buttons.push(
                            clickable_button(
                                theme,
                                format!("browser-mcp-probe-{}", preset.id),
                                fl!("settings-mcp-probe"),
                                !state.busy,
                                cx.listener(move |this, _, _, cx| {
                                    this.gateway_probe(item.clone(), cx);
                                }),
                            )
                            .into_any_element(),
                        );
                    }
                    let item = record.clone();
                    buttons.push(
                        clickable_button(
                            theme,
                            format!("browser-mcp-toggle-{}", preset.id),
                            if record.server.enabled {
                                fl!("settings-mcp-disable")
                            } else {
                                fl!("settings-mcp-enable")
                            },
                            !state.busy,
                            cx.listener(move |this, _, _, cx| {
                                this.gateway_toggle_enabled(item.clone(), cx);
                            }),
                        )
                        .into_any_element(),
                    );
                }
                let item = record.clone();
                buttons.push(
                    clickable_button(
                        theme,
                        format!("browser-mcp-configure-{}", preset.id),
                        if trusted {
                            fl!("settings-browser-mcp-configure")
                        } else {
                            fl!("settings-browser-mcp-review")
                        },
                        !state.busy,
                        cx.listener(move |this, _, window, cx| {
                            this.gateway_open_in_mcp(item.clone(), window, cx);
                        }),
                    )
                    .into_any_element(),
                );
                let item = record.clone();
                let confirm = state.confirm.as_ref() == Some(record);
                buttons.push(
                    clickable_button(
                        theme,
                        format!("browser-mcp-remove-{}", preset.id),
                        if confirm {
                            fl!("settings-mcp-confirm")
                        } else {
                            fl!("settings-mcp-remove")
                        },
                        !state.busy,
                        cx.listener(move |this, _, _, cx| {
                            this.gateway_request_remove(item.clone(), cx);
                        }),
                    )
                    .into_any_element(),
                );
            }
        }

        // Never let a toggle save (and thereby approve) an untrusted fleet record
        // without the user reviewing the full command in Settings > MCP first.
        let allow_headless = existing.is_none_or(|record| state.settings.trusted(record));
        if preset == PLAYWRIGHT && allow_headless {
            let headless = existing.map_or(state.playwright_headless, |r| {
                r.server.args.iter().any(|arg| arg == "--headless")
            });
            let record_opt = existing.cloned();
            let label = if headless {
                format!("✓ {}", fl!("settings-browser-mcp-headless"))
            } else {
                fl!("settings-browser-mcp-headless")
            };
            buttons.push(
                clickable_button(
                    theme,
                    "browser-mcp-playwright-headless",
                    label,
                    !state.busy,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(record) = &record_opt {
                            this.gateway_toggle_headless(record.clone(), cx);
                        } else {
                            this.gateway.playwright_headless = !this.gateway.playwright_headless;
                            cx.notify();
                        }
                    }),
                )
                .into_any_element(),
            );
        }

        if let Some(install_url) = preset.install_url {
            buttons.push(
                clickable_button(
                    theme,
                    format!("browser-mcp-install-{}", preset.id),
                    fl!("settings-browser-mcp-install-extension"),
                    true,
                    cx.listener(move |_, _, _, cx| cx.open_url(install_url)),
                )
                .into_any_element(),
            );
        }
        let docs_url = preset.docs_url;
        buttons.push(
            clickable_button(
                theme,
                format!("browser-mcp-docs-{}", preset.id),
                fl!("settings-browser-mcp-docs"),
                true,
                cx.listener(move |_, _, _, cx| cx.open_url(docs_url)),
            )
            .into_any_element(),
        );

        let badge_color = match existing {
            Some(r) if state.settings.trusted(r) && r.server.enabled => theme.primary(),
            Some(_) => theme.ink(0xe3b341),
            None => theme.subtext(),
        };

        let mut card = ui::card(theme)
            .debug_selector(move || row_id.clone())
            .py(px(12.))
            .gap(px(8.))
            .child(
                div()
                    .row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.foreground))
                            .child(preset.name),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(badge_color))
                            .child(status),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(theme.subtext()))
                    .child(description),
            );

        if let Some(hint) = setup_hint {
            card = card.child(
                div()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(rgb(theme.muted))
                    .child(hint),
            );
        }

        card.child(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(command_preview),
        )
        .child(action_row(buttons))
    }
}
