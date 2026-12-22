//! The macOS-style sidebar (search box, All/Modified tabs, squircle panes),
//! top breadcrumb/history bar, and bottom save status footer.
// i18n: migrated
use super::{search::Filter, *};

pub(super) const NAVIGATION_PADDING: f32 = 12.;

impl SettingsWindow {
    pub(super) fn navigation(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::panel_resize::{PanelDrag, Side, outer_handle};
        let theme = &self.theme;
        let mut items: Vec<AnyElement> = Vec::new();
        let mut prev_cluster = None;
        for (index, &pane) in Pane::ALL.iter().enumerate() {
            if let Some(prev) = prev_cluster
                && prev != pane.cluster()
            {
                items.push(
                    div()
                        .h(px(1.))
                        .mx(px(8.))
                        .my(px(4.))
                        .bg(rgb(theme.active))
                        .into_any_element(),
                );
            }
            items.push(self.navigation_row(index, pane, cx).into_any_element());
            prev_cluster = Some(pane.cluster());
        }
        div()
            .id("settings-navigation")
            .role(Role::Navigation)
            .aria_label(fl!("settings-sections-label"))
            .relative()
            .w(px(self.navigation_width.width(self.viewport_width)))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<PanelDrag>, _, cx| {
                    if *event.drag(cx) == PanelDrag::SettingsNavigation
                        && this.navigation_width.drag(
                            Side::start(),
                            event.bounds,
                            crate::panel_resize::edge_x(event, cx),
                        )
                    {
                        cx.notify();
                    }
                }),
            )
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .p(px(NAVIGATION_PADDING))
            .gap(px(4.))
            .bg(rgb(mix(theme.surface, theme.background, 25)))
            .border_e(px(1.))
            .border_color(rgb(theme.active))
            .child(
                div()
                    .debug_selector(|| "settings-nav-search".into())
                    .child(self.nav_search.clone()),
            )
            .child(self.search_filter_tabs(cx))
            .child(
                self.scroll_area(
                    scrollbar::Pane::Sections,
                    div()
                        .id("settings-sections")
                        .debug_selector(|| "settings-sections".into())
                        .role(Role::TabList)
                        .aria_label(fl!("settings-sections"))
                        .aria_orientation(Orientation::Vertical)
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .overflow_y_scroll()
                        .track_scroll(&self.navigation_scroll)
                        .children(items),
                    cx,
                ),
            )
            // Outside the border, so the section list's scrollbar can sit
            // flush with it as the page's does with the window's edge.
            .child(outer_handle(
                "settings-navigation-resize",
                Side::start(),
                PanelDrag::SettingsNavigation,
                cx.listener(|this, _, _, cx| {
                    this.navigation_width.reset();
                    cx.notify();
                }),
            ))
    }

    fn search_filter_tabs(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let modified_count = self.modified_count();
        div()
            .debug_selector(|| "settings-search-filters".into())
            .w_full()
            .min_w_0()
            .row()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .gap_y(px(2.))
            .px(px(2.))
            .mt(px(2.))
            .mb(px(4.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .children(Filter::ALL.into_iter().map(|filter| {
                let active = self.search_filter == filter;
                let accented = active && filter == Filter::Modified;
                let id = format!("settings-filter-{}", filter.slug());
                let selector = id.clone();
                let label_selector = format!("{id}-label");
                let count =
                    (filter == Filter::Modified && modified_count > 0).then_some(modified_count);
                let indicator = if active {
                    rgb(if accented {
                        theme.primary()
                    } else {
                        theme.foreground
                    })
                    .into()
                } else {
                    transparent_black()
                };
                div()
                    .id(ElementId::Name(id.into()))
                    .debug_selector(move || selector.clone())
                    .role(Role::Button)
                    .aria_label(filter.label())
                    .aria_toggled(if active {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .min_w_0()
                    .pt(px(2.))
                    .pb(px(6.))
                    .mb(px(-1.))
                    .border_b_2()
                    .border_color(indicator)
                    .row()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(11.5))
                    .line_height(px(15.))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(rgb(if accented {
                        theme.primary()
                    } else if active {
                        theme.foreground
                    } else {
                        theme.subtext()
                    }))
                    .cursor_pointer()
                    .when(!active, |tab| {
                        tab.hover(|tab| tab.text_color(rgb(theme.foreground)))
                    })
                    .child(
                        div()
                            .debug_selector(move || label_selector.clone())
                            .min_w_0()
                            .child(filter.label()),
                    )
                    .children(count.map(|count| {
                        div()
                            .debug_selector(|| "settings-filter-modified-count".into())
                            .flex_none()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(rgb(if active {
                                theme.primary_wash()
                            } else {
                                theme.active
                            }))
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(if active {
                                theme.primary()
                            } else {
                                theme.subtext()
                            }))
                            .child(count.to_string())
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_search_filter(filter, cx);
                    }))
            }))
    }

    fn pane_badge(&self, pane: Pane, cx: &App) -> Option<String> {
        match pane {
            Pane::Providers => self.providers_badge(cx),
            #[cfg(feature = "cloud")]
            Pane::Cloud => {
                let count = crate::cloud::enabled().len();
                Some(fl!("settings-badge-on", count = count))
            }
            Pane::Remote => Some(if self.config.remote.enabled {
                fl!("settings-badge-live")
            } else {
                fl!("settings-badge-off")
            }),
            Pane::Labs => {
                let count = crate::config::Feature::ALL
                    .iter()
                    .filter(|f| !f.is_cloud() && self.config.features.enabled(**f))
                    .count();
                (count > 0).then(|| count.to_string())
            }
            _ => None,
        }
    }

    fn navigation_row(&self, index: usize, pane: Pane, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let selected = !self.showing_search() && self.section.pane() == pane;
        let badge = self.pane_badge(pane, cx);
        let root = pane.root();
        div()
            .id(("settings-section", index))
            .role(Role::Tab)
            .aria_label(pane.label())
            .aria_selected(selected)
            .relative()
            .map(|row| {
                #[cfg(all(feature = "integration-test", target_os = "macos"))]
                let row = row.child(native::probe(index));
                row
            })
            .debug_selector(move || pane.selector())
            .row()
            .items_center()
            .gap(px(9.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(corners::CONTROL))
            .cursor_pointer()
            .when(selected, |el| el.bg(rgb(theme.primary_wash())))
            .hover(|el| el.bg(rgb(theme.active)))
            .child(ui::squircle(pane.icon(), pane.squircle_color(), 22.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .child(pane.label()),
            )
            .children(badge.map(|text| {
                div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(rgb(if selected {
                        theme.primary()
                    } else {
                        theme.subtext()
                    }))
                    .child(text)
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.select_section(root, window, cx)))
    }

    /// Top breadcrumb & Back/Forward history bar above the Settings body.
    pub(super) fn body_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let searching = self.showing_search();
        let pane = self.section.pane();
        let is_subpage = !searching && !self.section.is_pane_root();
        let can_back = !self.nav_back.is_empty() || is_subpage;
        let can_forward = !self.nav_forward.is_empty();
        let nav_button = |id: &'static str, icon: &'static str, label: String, enabled: bool| {
            let btn = div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .aria_label(label)
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::CONTROL))
                .when(enabled, |b| {
                    b.cursor_pointer().hover(|s| s.bg(rgb(theme.active)))
                })
                .when(!enabled, |b| b.opacity(0.35))
                .child(
                    svg()
                        .path(icon)
                        .size(px(14.))
                        .text_color(rgb(theme.foreground)),
                );
            crate::accessibility::disabled(btn, !enabled)
        };
        let back = nav_button(
            "settings-nav-back",
            "icons/chevron-left.svg",
            fl!("settings-nav-back"),
            can_back,
        )
        .when(can_back, |b| {
            b.on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx)))
        });
        let forward = nav_button(
            "settings-nav-forward",
            "icons/chevron-right.svg",
            fl!("settings-nav-forward"),
            can_forward,
        )
        .when(can_forward, |b| {
            b.on_click(cx.listener(|this, _, window, cx| this.go_forward(window, cx)))
        });

        let crumb = if searching {
            div()
                .row()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(fl!("settings-results")),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.subtext()))
                        .child(fl!(
                            "settings-search-results-count",
                            count = self.visible_results().len()
                        )),
                )
        } else if is_subpage {
            let root = pane.root();
            div()
                .row()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id("settings-breadcrumb-parent")
                        .debug_selector(|| "settings-breadcrumb-parent".into())
                        .role(Role::Button)
                        .aria_label(pane.label())
                        .text_size(px(14.))
                        .text_color(rgb(theme.subtext()))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(theme.foreground)))
                        .child(pane.label())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_section(root, window, cx)
                        })),
                )
                .child(
                    svg()
                        .path("icons/chevron-right.svg")
                        .size(px(12.))
                        .text_color(rgb(theme.muted)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.section.label()),
                )
        } else {
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(pane.label())
        };

        div()
            .debug_selector(|| "settings-body-toolbar".into())
            .flex_none()
            .h(px(40.))
            .px(px(20.))
            .row()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.background))
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(2.))
                    .child(back)
                    .child(forward),
            )
            .child(div().flex_1().min_w_0().child(crumb))
            .when(searching, |bar| {
                bar.child(
                    ui::button(
                        theme,
                        "settings-clear-search",
                        fl!("settings-filter-clear"),
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.clear_search(cx))),
                )
            })
    }

    fn pending_drafts(&self) -> Vec<String> {
        [
            (self.theme_dirty(), fl!("settings-draft-theme")),
            (self.layout_intent.is_some(), fl!("settings-draft-layout")),
            (self.sidebar_dirty(), fl!("settings-draft-sidebar")),
        ]
        .into_iter()
        .filter_map(|(dirty, name)| dirty.then_some(name))
        .collect()
    }

    pub(super) fn footer_text(&self) -> String {
        let pending = self.pending_drafts();
        if let Some(error) = &self.error {
            error.clone()
        } else if self.loading {
            fl!("settings-loading")
        } else if let Some(status) = &self.status {
            status.clone()
        } else if pending.is_empty() {
            match self.section {
                // Its account fields are a form with their own Save button.
                #[cfg(feature = "cloud")]
                Section::CloudDevices => {
                    fl!("settings-saved-cloud")
                }
                _ => fl!("settings-saved"),
            }
        } else {
            fl!("settings-unsaved", drafts = pending.join(", "))
        }
    }

    pub(super) fn footer(&self, cx: &mut Context<Self>) -> Div {
        let pending = self.pending_drafts();
        let text = self.footer_text();
        div()
            .flex_none()
            .min_h(px(36.))
            .px(px(16.))
            .row()
            .items_center()
            .gap(px(12.))
            .border_t_1()
            .border_color(rgb(self.theme.active))
            .text_size(px(11.))
            .when(!pending.is_empty() && self.error.is_none(), |footer| {
                footer.child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .bg(rgb(self.theme.ink(0xe3b341))),
                )
            })
            .child(
                div()
                    .id("settings-footer-status")
                    .debug_selector(|| "settings-footer-status".into())
                    .role(Role::Status)
                    .aria_label(SharedString::from(text.clone()))
                    .flex_1()
                    .min_w_0()
                    .child(text),
            )
            .when(!pending.is_empty(), |footer| {
                footer.child(
                    self.control_choice(
                        "settings-footer-save",
                        fl!("settings-save-now"),
                        false,
                        !self.busy(),
                    )
                    .debug_selector(|| "settings-footer-save".into())
                    .role(Role::Button)
                    .aria_label(fl!("settings-save-now"))
                    .flex_none()
                    .px(px(10.))
                    .py(px(3.))
                    .on_click(cx.listener(|this, _, _, cx| this.save_pending_drafts(cx))),
                )
            })
            .child(
                self.control_choice(
                    "settings-footer-reload",
                    fl!("settings-reload"),
                    false,
                    true,
                )
                .debug_selector(|| "settings-footer-reload".into())
                .role(Role::Button)
                .aria_label(fl!("settings-reload"))
                .flex_none()
                .px(px(10.))
                .py(px(3.))
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
    }

    pub(super) fn select_section(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.section;
        if self.switch_section(section, window, cx) && previous != section {
            self.nav_back.push(previous);
            self.nav_forward.clear();
        }
    }

    pub(super) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from_history = self.nav_back.last().copied();
        let target = if let Some(prev) = from_history {
            prev
        } else if !self.section.is_pane_root() {
            self.section.pane().root()
        } else {
            return;
        };
        let previous = self.section;
        if self.switch_section(target, window, cx) {
            if from_history.is_some() {
                self.nav_back.pop();
            }
            if previous != target {
                self.nav_forward.push(previous);
            }
        }
    }

    pub(super) fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&next) = self.nav_forward.last() else {
            return;
        };
        let previous = self.section;
        if self.switch_section(next, window, cx) {
            self.nav_forward.pop();
            if previous != next {
                self.nav_back.push(previous);
            }
        }
    }

    fn switch_section(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.hover_theme(None, cx);
        self.drop_number_preview(cx);
        if !self.finish_number_edit(true, cx) {
            self.finish_number_edit(false, cx);
        }
        if !self.finish_hex_edit(true, cx) {
            if self.busy() {
                return false;
            }
            self.finish_hex_edit(false, cx);
        }
        if !self.finish_code_edit(true, cx) {
            self.finish_code_edit(false, cx);
        }
        self.dropdown = None;
        self.dismiss_control_font_picker(window, cx);
        self.clear_search(cx);
        if section == Section::Notifications {
            crate::window::system_notifications::refresh_service_state(cx);
        }
        if self.section == Section::Voice {
            self.dismiss_voice_sheet(cx);
        }
        self.section = section;
        // A page opened from search or elsewhere shows in a short list too.
        self.navigation_scroll.scroll_to_item(section.nav_item());
        if section == Section::Code {
            self.open_code_page(window, cx);
            self.open_px0_settings(cx);
        }
        if section == Section::Chat {
            self.open_chat_env_settings(cx);
            self.open_chat_agents(cx);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if section == Section::Machines {
            self.open_machines(cx);
        }
        if section == Section::Voice {
            self.open_voice(cx);
        }
        if section == Section::TextShortcuts {
            self.open_text_shortcuts_page(cx);
        }
        #[cfg(feature = "mcp")]
        if matches!(section, Section::Mcp | Section::Browser) {
            self.open_gateway(cx);
        }
        if section == Section::Providers {
            self.open_providers(cx);
        }
        if section == Section::RemoteControl {
            self.open_remote_control(cx);
        } else {
            self.close_remote_control();
        }
        if section == Section::ServerDeploy {
            self.open_server_deploy(cx);
        }
        if section == Section::Fleet {
            self.open_fleet(cx);
        } else {
            self.close_fleet();
        }
        if section == Section::Vault {
            self.open_vault_page(cx);
        } else {
            self.close_vault_page();
        }
        self.body_scroll.set_offset(Point::default());
        window.focus(&self.focus, cx);
        if section == Section::Integrations {
            let _ = self
                .source
                .update(cx, |source, cx| source.load_integrations(cx));
        }
        if matches!(section, Section::General | Section::Tabs) {
            self.sync_remote_history(false, cx);
        }
        #[cfg(feature = "cloud")]
        if section == Section::CloudDevices {
            self.open_cloud_devices(cx);
        }
        cx.notify();
        true
    }
}
