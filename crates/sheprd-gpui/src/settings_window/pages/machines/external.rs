//! Settings > Virtual machines: External MCP broker & macOS menu bar controls.
//!
//! Lets users opt into the bundled `SheprdVMMenuBar.app` and local
//! `sheprd-machine-broker` user service so external MCP clients (Claude
//! Desktop, Cursor, Moltis, etc.) can drive their VMs, while `Sheprd.app`
//! itself continues using direct `sheprd-vm` XPC + `sheprd-machine-host`.
// i18n: migrated
use crate::{
    config::preferences::Preference,
    i18n::fl,
    machine::broker::{self, ExternalStatus},
    settings_window::{SettingsWindow, ui},
};
use gpui::{prelude::*, *};
use std::path::PathBuf;

/// Default label stamped onto bearer tokens minted from Settings.
const SETTINGS_TOKEN_LABEL: &str = "External MCP Client"; // i18n: data

/// Fallback display path when `sheprd-machine-broker` is not yet bundled.
#[cfg(target_os = "macos")]
const DEFAULT_BROKER_DISPLAY: &str =
    "/Applications/Sheprd.app/Contents/MacOS/sheprd-machine-broker"; // i18n: data
#[cfg(not(target_os = "macos"))]
const DEFAULT_BROKER_DISPLAY: &str = "sheprd-machine-broker"; // i18n: data

#[derive(Default)]
pub(in crate::settings_window) struct ExternalMcpState {
    pub(super) status: ExternalStatus,
    #[cfg(target_os = "macos")]
    pub(super) busy_menubar: bool,
    pub(super) busy_broker: bool,
    pub(super) busy_token: bool,
    #[cfg(target_os = "macos")]
    pending_menubar_save: Option<bool>,
    pending_broker_save: Option<bool>,
    pub(super) status_notice: Option<String>,
    pub(super) status_error: Option<String>,
    probes: u64,
}

impl SettingsWindow {
    /// Probes bundled binary, LaunchAgent, standalone menu bar, and bearer
    /// token status off the UI thread.
    pub(super) fn refresh_external_mcp(&mut self, cx: &mut Context<Self>) {
        self.machines.external.probes += 1;
        let probe_id = self.machines.external.probes;
        let task = cx
            .background_executor()
            .spawn(async { broker::probe_status() });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.machines.external.probes != probe_id {
                    return;
                }
                this.machines.external.status = status;
                cx.notify();
            });
        })
        .detach();
    }

    /// Completes any External MCP / Menu Bar toggle that was waiting on
    /// `Config::save_preference`. Only launches/installs after a successful
    /// config write; clears pending busy state when the write fails.
    pub(in crate::settings_window) fn finish_external_mcp_save(
        &mut self,
        saved: bool,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(enable) = self.machines.external.pending_menubar_save.take() {
            if saved {
                self.run_vm_menubar_action(enable, cx);
            } else {
                self.machines.external.busy_menubar = false;
                self.machines.external.status_notice = None;
            }
        }
        if let Some(enable) = self.machines.external.pending_broker_save.take() {
            if saved {
                self.run_mcp_broker_action(enable, cx);
            } else {
                self.machines.external.busy_broker = false;
                self.machines.external.status_notice = None;
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn toggle_vm_menubar(&mut self, enable: bool, cx: &mut Context<Self>) {
        if self.busy() || self.machines.external.busy_menubar {
            return;
        }
        self.machines.external.busy_menubar = true;
        self.machines.external.pending_menubar_save = Some(enable);
        self.machines.external.status_error = None;
        self.machines.external.status_notice = Some(if enable {
            fl!("settings-machines-external-menubar-starting")
        } else {
            fl!("settings-machines-external-menubar-stopping")
        });
        self.save_preference(Preference::MachineVmMenubar(enable), cx);
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn run_vm_menubar_action(&mut self, enable: bool, cx: &mut Context<Self>) {
        let work = cx.background_executor().spawn(async move {
            if enable {
                broker::launch_menubar().map(Some)
            } else {
                let _ = broker::stop_menubar();
                Ok(None)
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                this.machines.external.busy_menubar = false;
                match outcome {
                    Ok(Some(broker::MenuBarLaunch::AlreadyRunning)) => {
                        this.machines.external.status.menubar_running = true;
                        this.machines.external.status_notice =
                            Some(fl!("settings-machines-external-menubar-already-running"));
                    }
                    Ok(Some(broker::MenuBarLaunch::Launched { .. })) => {
                        this.machines.external.status.menubar_running = true;
                        this.machines.external.status_notice =
                            Some(fl!("settings-machines-external-menubar-started"));
                    }
                    Ok(None) => {
                        this.machines.external.status.menubar_running = false;
                        this.machines.external.status_notice =
                            Some(fl!("settings-machines-external-menubar-stopped"));
                    }
                    Err(error) => {
                        this.machines.external.status_notice = None;
                        this.machines.external.status_error = Some(error.to_string());
                    }
                }
                this.refresh_external_mcp(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_mcp_broker(&mut self, enable: bool, cx: &mut Context<Self>) {
        if self.busy() || self.machines.external.busy_broker {
            return;
        }
        self.machines.external.busy_broker = true;
        self.machines.external.pending_broker_save = Some(enable);
        self.machines.external.status_error = None;
        self.machines.external.status_notice = Some(if enable {
            fl!("settings-machines-external-broker-installing")
        } else {
            fl!("settings-machines-external-broker-uninstalling")
        });
        self.save_preference(Preference::MachineMcpBroker(enable), cx);
        cx.notify();
    }

    fn run_mcp_broker_action(&mut self, enable: bool, cx: &mut Context<Self>) {
        let work = cx.background_executor().spawn(async move {
            if enable {
                broker::install_broker_service()
            } else {
                broker::uninstall_broker_service()
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                this.machines.external.busy_broker = false;
                match outcome {
                    Ok(()) => {
                        this.machines.external.status.broker_installed = enable;
                        this.machines.external.status.broker_running = enable;
                        this.machines.external.status_notice = Some(if enable {
                            fl!("settings-machines-external-broker-installed")
                        } else {
                            fl!("settings-machines-external-broker-uninstalled")
                        });
                    }
                    Err(error) => {
                        this.machines.external.status_notice = None;
                        this.machines.external.status_error = Some(error.to_string());
                    }
                }
                this.refresh_external_mcp(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_stdio_mcp_config(&mut self, cx: &mut Context<Self>) {
        let bin = self
            .machines
            .external
            .status
            .broker_bin
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_BROKER_DISPLAY));
        let snippet = broker::stdio_mcp_config(&bin);
        crate::window::clipboard::write::write_item(ClipboardItem::new_string(snippet), cx);
        self.machines.external.status_error = None;
        self.machines.external.status_notice = Some(fl!("settings-machines-external-copied-stdio"));
        cx.notify();
    }

    fn create_and_copy_http_mcp_config(&mut self, cx: &mut Context<Self>) {
        if self.machines.external.busy_token {
            return;
        }
        self.machines.external.busy_token = true;
        self.machines.external.status_error = None;
        self.machines.external.status_notice =
            Some(fl!("settings-machines-external-token-creating"));
        cx.notify();

        let work = cx
            .background_executor()
            .spawn(async { broker::create_bearer_token(SETTINGS_TOKEN_LABEL) });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                this.machines.external.busy_token = false;
                match outcome {
                    Ok(token) => {
                        let snippet = broker::http_mcp_config(broker::DEFAULT_MCP_HTTP_URL, &token);
                        crate::window::clipboard::write::write_item(
                            ClipboardItem::new_string(snippet),
                            cx,
                        );
                        this.machines.external.status_notice =
                            Some(fl!("settings-machines-external-copied-http"));
                    }
                    Err(error) => {
                        this.machines.external.status_notice = None;
                        this.machines.external.status_error = Some(error.to_string());
                    }
                }
                this.refresh_external_mcp(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn create_and_copy_bearer_token(&mut self, cx: &mut Context<Self>) {
        if self.machines.external.busy_token {
            return;
        }
        self.machines.external.busy_token = true;
        self.machines.external.status_error = None;
        self.machines.external.status_notice =
            Some(fl!("settings-machines-external-token-creating"));
        cx.notify();

        let work = cx
            .background_executor()
            .spawn(async { broker::create_bearer_token(SETTINGS_TOKEN_LABEL) });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                this.machines.external.busy_token = false;
                match outcome {
                    Ok(token) => {
                        crate::window::clipboard::write::write_item(
                            ClipboardItem::new_string(token),
                            cx,
                        );
                        this.machines.external.status_notice =
                            Some(fl!("settings-machines-external-token-created"));
                    }
                    Err(error) => {
                        this.machines.external.status_notice = None;
                        this.machines.external.status_error = Some(error.to_string());
                    }
                }
                this.refresh_external_mcp(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke_all_mcp_tokens(&mut self, cx: &mut Context<Self>) {
        if self.machines.external.busy_token {
            return;
        }
        self.machines.external.busy_token = true;
        self.machines.external.status_error = None;
        self.machines.external.status_notice =
            Some(fl!("settings-machines-external-token-revoking"));
        cx.notify();

        let work = cx
            .background_executor()
            .spawn(async { broker::revoke_all_tokens() });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                this.machines.external.busy_token = false;
                match outcome {
                    Ok(()) => {
                        this.machines.external.status.active_tokens = 0;
                        this.machines.external.status_notice =
                            Some(fl!("settings-machines-external-tokens-revoked"));
                    }
                    Err(error) => {
                        this.machines.external.status_notice = None;
                        this.machines.external.status_error = Some(error.to_string());
                    }
                }
                this.refresh_external_mcp(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_external_mcp(&self, cx: &Context<Self>) -> Div {
        let ext = &self.machines.external;
        let status = &ext.status;
        let green = self.theme.palette[2];
        let amber = self.theme.palette[3];
        let muted = self.theme.muted;

        let broker_checked =
            status.broker_installed || (self.config.machine.mcp_broker && status.broker_running);
        let broker_enabled = !self.busy() && !ext.busy_broker && status.broker_bin.is_some();
        let broker_dot = if status.broker_running {
            green
        } else if status.broker_installed {
            amber
        } else {
            muted
        };
        let broker_desc = if ext.busy_broker {
            ext.status_notice
                .clone()
                .unwrap_or_else(|| fl!("settings-machines-external-broker-description"))
        } else if status.broker_running {
            fl!(
                "settings-machines-external-broker-running",
                addr = broker::DEFAULT_MCP_HTTP_ADDR
            )
        } else if status.broker_installed {
            fl!("settings-machines-external-broker-installed-stopped")
        } else if status.broker_bin.is_none() {
            fl!("settings-machines-external-broker-missing")
        } else {
            fl!("settings-machines-external-broker-description")
        };
        let broker_toggle = ui::toggle(
            &self.theme,
            "machine-external-broker-toggle",
            broker_checked,
            broker_enabled,
        )
        .when(broker_enabled, |toggle| {
            let next = !broker_checked;
            toggle.on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_mcp_broker(next, cx);
            }))
        });
        let broker_row = ui::row(
            &self.theme,
            "machine-external-broker",
            fl!("settings-machines-external-broker"),
        )
        .dot(broker_dot)
        .description(broker_desc)
        .switch(broker_toggle);

        let token_actions_enabled = !ext.busy_token && status.broker_bin.is_some();
        let copy_stdio = ui::button(
            &self.theme,
            "machine-external-copy-stdio",
            fl!("settings-machines-external-copy-stdio"),
            true,
        )
        .on_click(cx.listener(|this, _, _, cx| this.copy_stdio_mcp_config(cx)));

        let copy_http = ui::button(
            &self.theme,
            "machine-external-copy-http",
            fl!("settings-machines-external-copy-http"),
            token_actions_enabled,
        )
        .when(token_actions_enabled, |button| {
            button.on_click(cx.listener(|this, _, _, cx| this.create_and_copy_http_mcp_config(cx)))
        });

        let config_row = ui::row(
            &self.theme,
            "machine-external-config",
            fl!("settings-machines-external-config"),
        )
        .description(fl!("settings-machines-external-config-description"))
        .stacked()
        .control(copy_stdio)
        .control(copy_http);

        let token_desc = if ext.busy_token {
            ext.status_notice
                .clone()
                .unwrap_or_else(|| fl!("settings-machines-external-tokens-description"))
        } else if status.active_tokens == 0 {
            fl!("settings-machines-external-tokens-none")
        } else {
            fl!(
                "settings-machines-external-tokens-count",
                count = status.active_tokens.to_string(),
                addr = broker::DEFAULT_MCP_HTTP_ADDR
            )
        };
        let create_token = ui::button(
            &self.theme,
            "machine-external-token-create",
            fl!("settings-machines-external-token-create"),
            token_actions_enabled,
        )
        .when(token_actions_enabled, |button| {
            button.on_click(cx.listener(|this, _, _, cx| this.create_and_copy_bearer_token(cx)))
        });
        let revoke_enabled = token_actions_enabled && status.active_tokens > 0;
        let revoke_tokens = ui::button(
            &self.theme,
            "machine-external-token-revoke",
            fl!("settings-machines-external-token-revoke"),
            revoke_enabled,
        )
        .when(revoke_enabled, |button| {
            button.on_click(cx.listener(|this, _, _, cx| this.revoke_all_mcp_tokens(cx)))
        });
        let tokens_row = ui::row(
            &self.theme,
            "machine-external-tokens",
            fl!("settings-machines-external-tokens"),
        )
        .description(token_desc)
        .last()
        .control(create_token)
        .control(revoke_tokens);

        let mut card = ui::card(&self.theme);
        #[cfg(target_os = "macos")]
        {
            let menubar_checked = status.menubar_running || self.config.machine.vm_menubar;
            let menubar_enabled = !self.busy()
                && !ext.busy_menubar
                && (status.menubar_running || status.has_menubar_app());
            let menubar_dot = if status.menubar_running { green } else { muted };
            let menubar_desc = if ext.busy_menubar {
                ext.status_notice
                    .clone()
                    .unwrap_or_else(|| fl!("settings-machines-external-menubar-description"))
            } else if status.menubar_running && status.standalone_menubar.is_some() {
                fl!("settings-machines-external-menubar-running-standalone")
            } else if status.menubar_running {
                fl!("settings-machines-external-menubar-running")
            } else if status.standalone_menubar.is_some() {
                fl!("settings-machines-external-menubar-standalone-installed")
            } else if status.has_menubar_app() {
                fl!("settings-machines-external-menubar-description")
            } else {
                fl!("settings-machines-external-menubar-missing")
            };
            let menubar_toggle = ui::toggle(
                &self.theme,
                "machine-external-menubar-toggle",
                menubar_checked,
                menubar_enabled,
            )
            .when(menubar_enabled, |toggle| {
                let next = !menubar_checked;
                toggle.on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_vm_menubar(next, cx);
                }))
            });
            let menubar_row = ui::row(
                &self.theme,
                "machine-external-menubar",
                fl!("settings-machines-external-menubar"),
            )
            .dot(menubar_dot)
            .description(menubar_desc)
            .switch(menubar_toggle);
            card = card.child(menubar_row);
        }

        card = card.child(broker_row).child(config_row).child(tokens_row);

        div()
            .debug_selector(|| "machine-external-section".into())
            .flex()
            .flex_col()
            .child(ui::section(
                &self.theme,
                &fl!("settings-machines-external-section"),
                None,
            ))
            .child(card)
            .when_some(ext.status_notice.clone(), |section, notice| {
                section.child(
                    div()
                        .debug_selector(|| "machine-external-notice".into())
                        .child(self.control_note(notice)),
                )
            })
            .when_some(ext.status_error.clone(), |section, error| {
                section.child(
                    div()
                        .debug_selector(|| "machine-external-error".into())
                        .pt(px(6.))
                        .px(px(4.))
                        .text_size(px(11.))
                        .line_height(px(15.))
                        .text_color(rgb(self.theme.palette[1]))
                        .child(error),
                )
            })
    }
}
