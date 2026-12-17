//! GPUI rendering for Stateful Coordinator Bots (`Home`, `Memory & Soul`, `Triggers & Waits`).

use super::{
    coordinator::{
        BotDetail, CoordinatorAction, CoordinatorInputs, CoordinatorTab, format_run_kind,
        format_schedule, format_timestamp, format_wait_kind,
    },
    render::{
        badge, between_row, card, col, empty_card, input_box, muted, section_heading, wrap_row,
    },
};
use crate::{SheprdWindow, config::corners, i18n::fl, multiline_input::MultilineInput};
use gpui::{prelude::*, *};
use sheprd_bots::ItemStatus;
use sheprd_chat_protocol::Agent;

impl SheprdWindow {
    pub(super) fn render_coordinator_bots(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let busy = self.bots.coordinator.pending.is_some();
        div()
            .id("coordinator-bots-panel")
            .flex()
            .size_full()
            .bg(rgb(t.background))
            .text_color(rgb(t.foreground))
            .child(
                self.render_coordinator_sidebar(busy, cx)
                    .id("coord-nav")
                    .overflow_y_scroll(),
            )
            .child(
                div()
                    .id("coord-detail")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(self.render_coordinator_detail(busy, cx)),
            )
            .into_any_element()
    }

    fn render_coordinator_sidebar(&self, busy: bool, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let coord = &self.bots.coordinator;
        let size = self.config.ui.size;
        let mut nav = col()
            .min_w_0()
            .gap_3()
            .p_4()
            .w(px(265.))
            .flex_none()
            .child(
                div()
                    .text_size(px(size + 6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!("sidebar-activity-bots")),
            )
            .child(self.render_bot_mode_switch(cx))
            .child(
                wrap_row()
                    .child(self.coord_button(
                        "coord-new-bot",
                        "+ New coordinator bot",
                        CoordinatorAction::StartNewBot,
                        true,
                        busy || coord.demo_mode,
                        cx,
                    ))
                    .child(self.coord_button(
                        "coord-refresh",
                        "Refresh",
                        CoordinatorAction::Refresh,
                        false,
                        busy || coord.demo_mode,
                        cx,
                    )),
            );

        if coord.demo_mode {
            return nav.child(empty_card(
                t,
                "Demo mode active. Local coordinator bots are isolated.",
            ));
        }
        if let Some(op) = &coord.pending {
            nav = nav.child(badge(size, t.surface, t.subtext(), op.label()));
        }
        if coord.bots.is_empty() && coord.loaded {
            nav = nav.child(empty_card(
                t,
                "No coordinator bots yet. Create one to track items, memory, and schedules.",
            ));
        }

        for bot in &coord.bots {
            let selected = !coord.creating && coord.selected.as_ref() == Some(&bot.slug);
            let fill = if selected { t.primary_wash() } else { t.active };
            let slug = bot.slug.clone();
            let mut sub = format!("@{}", bot.slug.as_str());
            if !bot.agent.is_empty() {
                sub.push_str(&format!(" · {}", bot.agent));
            }
            if bot.paused {
                sub.push_str(" · Paused");
            }
            let mut row = div()
                .id(SharedString::from(format!(
                    "coord-bot-{}",
                    bot.slug.as_str()
                )))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .bg(rgb(fill))
                .rounded(px(corners::CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(t.surface)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(bot.name.clone()),
                        )
                        .child(muted(t, sub).text_size(px(size - 1.))),
                );
            if bot.needs_you_count > 0 {
                let bg = t.primary();
                row = row.child(
                    badge(size, bg, t.text_on(bg), bot.needs_you_count.to_string())
                        .font_weight(FontWeight::SEMIBOLD),
                );
            }
            nav = nav.child(row.on_click(cx.listener(move |this, _, _, cx| {
                this.coordinator_action(CoordinatorAction::SelectBot(slug.clone()), cx);
            })));
        }
        nav
    }

    fn render_coordinator_detail(&self, busy: bool, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let coord = &self.bots.coordinator;
        let size = self.config.ui.size;
        let mut container = col().min_w_0().gap_4().p_4().max_w(px(860.)).w_full();

        if let Some(error) = &coord.error {
            let err_ink = t.ink(t.palette[1]);
            container = container.child(
                card(t)
                    .border_1()
                    .border_color(rgb(err_ink))
                    .text_color(rgb(err_ink))
                    .child(error.clone()),
            );
        } else if let Some(notice) = &coord.status_notice {
            container = container.child(
                card(t)
                    .p_2()
                    .text_color(rgb(t.ink(t.palette[2])))
                    .child(notice.clone()),
            );
        }
        if let Some(op) = &coord.pending {
            container = container.child(
                div()
                    .p_2()
                    .bg(rgb(t.primary_wash()))
                    .rounded(px(corners::CONTROL))
                    .child(op.label()),
            );
        }

        if coord.demo_mode {
            return container
                .child(
                    div()
                        .text_size(px(size + 5.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Coordinator Bots"),
                )
                .child(empty_card(
                    t,
                    "Coordinator bots store SOUL.md, MEMORY.md, and items.sqlite3 under ~/.config/sheprd/bots/. In demo mode this panel stays offline and never reads your home folder or launches agents.",
                ));
        }

        let Some(inputs) = &coord.inputs else {
            return container;
        };
        if coord.creating {
            return self.render_new_coordinator_form(container, inputs, busy, cx);
        }
        let Some(detail) = &coord.detail else {
            return container.child(
                card(t)
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(size + 4.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Stateful Coordinator Bots"),
                    )
                    .child(muted(
                        t,
                        "Folder-backed AI teammates with SOUL.md, MEMORY.md, work items, recurring schedules, and one-shot waits.",
                    ))
                    .child(div().flex().child(self.coord_button(
                        "coord-empty-create",
                        "+ New coordinator bot",
                        CoordinatorAction::StartNewBot,
                        true,
                        busy,
                        cx,
                    ))),
            );
        };

        container = self.render_bot_header(container, detail, busy, cx);
        container = self.render_tab_bar(container, detail, cx);
        match coord.tab {
            CoordinatorTab::Home => self.render_home_tab(container, detail, inputs, busy, cx),
            CoordinatorTab::MemorySoul => {
                self.render_memory_soul_tab(container, detail, inputs, busy, cx)
            }
            CoordinatorTab::TriggersWaits => {
                self.render_triggers_waits_tab(container, detail, busy, cx)
            }
        }
    }

    fn render_new_coordinator_form(
        &self,
        container: Div,
        inputs: &CoordinatorInputs,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.theme;
        let selected_agent = &self.bots.coordinator.new_agent;
        let field = |label: &'static str, input: Entity<MultilineInput>, min_h: f32| {
            col()
                .gap_1()
                .child(muted(t, label))
                .child(input_box(t.surface, min_h, input))
        };
        let mut agent_row = wrap_row();
        for &agent in Agent::ALL {
            agent_row = agent_row.child(self.coord_button(
                format!("coord-new-agent-{}", agent.name()),
                agent.display_name(),
                CoordinatorAction::PickNewAgent(agent),
                selected_agent == agent.name(),
                busy,
                cx,
            ));
        }
        container
            .child(
                div()
                    .text_size(px(self.config.ui.size + 5.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("New coordinator bot"),
            )
            .child(muted(
                t,
                "Creates ~/.config/sheprd/bots/<slug>/ with bot.toml, SOUL.md, MEMORY.md, and items.sqlite3.",
            ))
            .child(field("Name", inputs.new_name.clone(), 36.))
            .child(field(
                "Slug · optional lowercase folder name (auto-derived from name if blank)",
                inputs.new_slug.clone(),
                36.,
            ))
            .child(col().gap_1().child(muted(t, "Agent")).child(agent_row))
            .child(field("Starter SOUL.md · optional", inputs.new_soul.clone(), 96.))
            .child(
                wrap_row()
                    .child(self.coord_button(
                        "coord-create-submit",
                        "Create coordinator bot",
                        CoordinatorAction::CreateBot,
                        true,
                        busy,
                        cx,
                    ))
                    .child(self.coord_button(
                        "coord-create-cancel",
                        "Cancel",
                        CoordinatorAction::CancelNewBot,
                        false,
                        busy,
                        cx,
                    )),
            )
    }

    fn render_bot_header(
        &self,
        container: Div,
        detail: &BotDetail,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.theme;
        let cfg = &detail.config;
        let size = self.config.ui.size;
        let repo_count = cfg.observed_repos.len();
        let repo_label = if repo_count == 1 {
            "1 observed repo".to_owned()
        } else {
            format!("{repo_count} observed repos")
        };
        let agent = if cfg.agent.is_empty() {
            "claude"
        } else {
            cfg.agent.as_str()
        };
        let meta = format!(
            "@{} · {agent} · {repo_label}{}",
            cfg.slug.as_str(),
            if cfg.paused { " · Paused" } else { "" }
        );
        let mut actions = wrap_row()
            .child(self.coord_button(
                "coord-open-home-chat",
                "Open Home Chat",
                CoordinatorAction::OpenHomeChat,
                true,
                busy,
                cx,
            ))
            .child(self.coord_button(
                "coord-toggle-pause",
                if cfg.paused { "Resume" } else { "Pause" },
                CoordinatorAction::TogglePause,
                false,
                busy,
                cx,
            ));

        actions = if self.bots.coordinator.confirm_delete {
            actions
                .child(self.coord_button(
                    "coord-confirm-delete",
                    "Confirm delete",
                    CoordinatorAction::ConfirmDeleteBot,
                    true,
                    busy,
                    cx,
                ))
                .child(self.coord_button(
                    "coord-cancel-delete",
                    "Cancel",
                    CoordinatorAction::CancelDeleteBot,
                    false,
                    busy,
                    cx,
                ))
        } else {
            actions.child(self.coord_button(
                "coord-request-delete",
                "Delete…",
                CoordinatorAction::RequestDeleteBot,
                false,
                busy,
                cx,
            ))
        };

        container.child(
            card(t)
                .child(
                    between_row()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(size + 6.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(cfg.name.clone()),
                                )
                                .child(muted(t, meta)),
                        )
                        .child(actions),
                )
                .child(
                    muted(t, format!("Home: {}", detail.home_path.display()))
                        .text_size(px(size - 1.)),
                ),
        )
    }

    fn render_tab_bar(&self, container: Div, detail: &BotDetail, cx: &Context<Self>) -> Div {
        let active_tab = self.bots.coordinator.tab;
        let needs_you = detail
            .items
            .iter()
            .filter(|i| i.status == ItemStatus::NeedsYou)
            .count();
        let home_label = if needs_you > 0 {
            format!("Home ({needs_you} needs you)")
        } else {
            "Home".to_owned()
        };
        let tw_count = detail.triggers.len() + detail.waits.len();
        let tw_label = if tw_count > 0 {
            format!("Triggers & Waits ({tw_count})")
        } else {
            "Triggers & Waits".to_owned()
        };
        container.child(
            wrap_row()
                .child(self.coord_button(
                    "coord-tab-home",
                    home_label,
                    CoordinatorAction::SelectTab(CoordinatorTab::Home),
                    active_tab == CoordinatorTab::Home,
                    false,
                    cx,
                ))
                .child(self.coord_button(
                    "coord-tab-memory-soul",
                    "Memory & Soul",
                    CoordinatorAction::SelectTab(CoordinatorTab::MemorySoul),
                    active_tab == CoordinatorTab::MemorySoul,
                    false,
                    cx,
                ))
                .child(self.coord_button(
                    "coord-tab-triggers-waits",
                    tw_label,
                    CoordinatorAction::SelectTab(CoordinatorTab::TriggersWaits),
                    active_tab == CoordinatorTab::TriggersWaits,
                    false,
                    cx,
                )),
        )
    }

    fn render_home_tab(
        &self,
        mut container: Div,
        detail: &BotDetail,
        inputs: &CoordinatorInputs,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.theme;
        let size = self.config.ui.size;

        let needs_you: Vec<_> = detail
            .items
            .iter()
            .filter(|i| i.status == ItemStatus::NeedsYou)
            .collect();
        let mut needs_sec = col().child(section_heading(size, "Needs you"));
        if needs_you.is_empty() {
            needs_sec = needs_sec.child(empty_card(t, "Nothing waiting on your decision."));
        } else {
            for item in needs_you {
                let mut el = card(t).border_1().border_color(rgb(t.primary())).child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("#{} · {}", item.number, item.title)),
                );
                if let Some(q) = &item.question {
                    el = el.child(div().child(q.ask.clone()));
                    if !q.options.is_empty() {
                        let mut opts = wrap_row();
                        for (idx, opt) in q.options.iter().enumerate() {
                            let rec = q.recommended == Some(idx);
                            let label = if rec {
                                format!("{opt} (Recommended)")
                            } else {
                                opt.clone()
                            };
                            opts = opts.child(self.coord_button(
                                format!("coord-answer-{}-opt-{idx}", item.number),
                                label,
                                CoordinatorAction::AnswerItem {
                                    number: item.number,
                                    answer: Some(opt.clone()),
                                },
                                rec,
                                busy,
                                cx,
                            ));
                        }
                        el = el.child(opts);
                    }
                } else if !item.description.is_empty() {
                    el = el.child(muted(t, item.description.clone()));
                }
                if let Some(reply_input) = inputs.reply_inputs.get(&item.number) {
                    el = el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(input_box(t.background, 36., reply_input.clone()).flex_1())
                            .child(self.coord_button(
                                format!("coord-answer-{}-send", item.number),
                                "Send",
                                CoordinatorAction::AnswerItem {
                                    number: item.number,
                                    answer: None,
                                },
                                true,
                                busy,
                                cx,
                            )),
                    );
                }
                needs_sec = needs_sec.child(el);
            }
        }
        container = container.child(needs_sec);

        let mut sug_sec = col().child(section_heading(size, "Suggestions"));
        if detail.suggestions.is_empty() {
            sug_sec = sug_sec.child(empty_card(
                t,
                "No open suggestions from proactive look-around.",
            ));
        } else {
            for s in &detail.suggestions {
                sug_sec = sug_sec.child(
                    card(t)
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(s.title.clone()),
                        )
                        .when(!s.why.is_empty(), |ui| ui.child(muted(t, s.why.clone())))
                        .child(
                            wrap_row()
                                .child(self.coord_button(
                                    format!("coord-suggest-accept-{}", s.id),
                                    "Do it",
                                    CoordinatorAction::AcceptSuggestion(s.id),
                                    true,
                                    busy,
                                    cx,
                                ))
                                .child(self.coord_button(
                                    format!("coord-suggest-dismiss-{}", s.id),
                                    "Dismiss",
                                    CoordinatorAction::DismissSuggestion(s.id),
                                    false,
                                    busy,
                                    cx,
                                )),
                        ),
                );
            }
        }
        container = container.child(sug_sec);

        let others: Vec<_> = detail
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i.status,
                    ItemStatus::Working | ItemStatus::Waiting | ItemStatus::Planned
                )
            })
            .collect();
        let mut items_sec = col()
            .child(section_heading(size, "Active & Waiting items"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(input_box(t.surface, 36., inputs.new_item_title.clone()).flex_1())
                    .child(self.coord_button(
                        "coord-add-item",
                        "+ Add item",
                        CoordinatorAction::AddItem,
                        false,
                        busy,
                        cx,
                    )),
            );
        if others.is_empty() {
            items_sec = items_sec.child(empty_card(t, "No active, waiting, or planned items."));
        } else {
            for item in others {
                let status = match item.status {
                    ItemStatus::Working => "Working",
                    ItemStatus::Waiting => "Waiting",
                    ItemStatus::Planned => "Planned",
                    _ => item.status.as_str(),
                };
                let mut row = card(t).gap_1().child(
                    between_row()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("#{} · {}", item.number, item.title)),
                        )
                        .child(badge(size, t.active, t.foreground, status)),
                );
                if let Some(note) = item.wait_note.as_deref().filter(|s| !s.trim().is_empty()) {
                    row = row.child(muted(t, format!("Waiting: {note}")));
                } else if !item.description.is_empty() {
                    row = row.child(muted(t, item.description.clone()));
                }
                items_sec = items_sec.child(row);
            }
        }
        container.child(items_sec)
    }

    fn render_memory_soul_tab(
        &self,
        mut container: Div,
        detail: &BotDetail,
        inputs: &CoordinatorInputs,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.theme;
        let cfg = &detail.config;
        let size = self.config.ui.size;
        let has_snaps = !detail.snapshots.is_empty();

        container = container.child(
            col()
                .child(section_heading(size, "SOUL.md"))
                .child(input_box(t.surface, 140., inputs.soul_editor.clone()))
                .child(wrap_row().child(self.coord_button(
                    "coord-save-soul",
                    "Save Soul",
                    CoordinatorAction::SaveSoul,
                    true,
                    busy,
                    cx,
                ))),
        );

        let undo_label = if has_snaps {
            format!("Undo last change ({})", detail.snapshots.len())
        } else {
            "Undo last change".to_owned()
        };
        container = container.child(
            col()
                .child(section_heading(size, "MEMORY.md"))
                .child(input_box(t.surface, 140., inputs.memory_editor.clone()))
                .child(
                    wrap_row()
                        .child(self.coord_button(
                            "coord-save-memory",
                            "Save Memory",
                            CoordinatorAction::SaveMemory,
                            true,
                            busy,
                            cx,
                        ))
                        .child(self.coord_button(
                            "coord-undo-memory",
                            undo_label,
                            CoordinatorAction::UndoMemory,
                            false,
                            busy || !has_snaps,
                            cx,
                        )),
                ),
        );

        let current_ws = self
            .bot_destination(cx)
            .map(|d| d.folder.display().to_string())
            .filter(|path| !cfg.observed_repos.iter().any(|r| r == path));
        let mut repos_sec = col().child(section_heading(size, "Observed repositories"));
        if cfg.observed_repos.is_empty() {
            repos_sec = repos_sec.child(empty_card(t, "No observed repositories yet."));
        } else {
            for (idx, repo) in cfg.observed_repos.iter().enumerate() {
                repos_sec = repos_sec.child(
                    between_row()
                        .p_2()
                        .bg(rgb(t.surface))
                        .rounded(px(corners::CONTROL))
                        .child(div().min_w_0().child(repo.clone()))
                        .child(self.coord_button(
                            format!("coord-remove-repo-{idx}"),
                            "Remove",
                            CoordinatorAction::RemoveObservedRepo(idx),
                            false,
                            busy,
                            cx,
                        )),
                );
            }
        }
        repos_sec = repos_sec.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(input_box(t.surface, 36., inputs.add_repo_path.clone()).flex_1())
                .child(self.coord_button(
                    "coord-add-repo",
                    "Add repo",
                    CoordinatorAction::AddObservedRepo(None),
                    false,
                    busy,
                    cx,
                )),
        );
        if let Some(ws_path) = current_ws {
            repos_sec = repos_sec.child(wrap_row().child(self.coord_button(
                "coord-quick-add-workspace-repo",
                format!("+ Add current workspace ({ws_path})"),
                CoordinatorAction::AddObservedRepo(Some(ws_path)),
                false,
                busy,
                cx,
            )));
        }
        container = container.child(repos_sec);

        let on_off = |b: bool| if b { "On" } else { "Off" };
        let mut bg_sec = col()
            .child(section_heading(size, "Dreaming & Look-around"))
            .child(
                wrap_row()
                    .child(self.coord_button(
                        "coord-toggle-dream",
                        format!(
                            "Dreaming ({}) · {}",
                            cfg.dream.at,
                            on_off(cfg.dream.enabled)
                        ),
                        CoordinatorAction::ToggleDreamEnabled,
                        cfg.dream.enabled,
                        busy,
                        cx,
                    ))
                    .child(self.coord_button(
                        "coord-toggle-dream-repos",
                        format!(
                            "Include observed repos · {}",
                            on_off(cfg.dream.include_observed_repos)
                        ),
                        CoordinatorAction::ToggleDreamIncludeObservedRepos,
                        cfg.dream.include_observed_repos,
                        busy,
                        cx,
                    ))
                    .child(self.coord_button(
                        "coord-toggle-look-around",
                        format!(
                            "Look-around (every {}h) · {}",
                            cfg.look_around.every_hours,
                            on_off(cfg.look_around.enabled)
                        ),
                        CoordinatorAction::ToggleLookAroundEnabled,
                        cfg.look_around.enabled,
                        busy,
                        cx,
                    )),
            )
            .child(muted(t, "Recent background runs"));

        if detail.background_runs.is_empty() {
            bg_sec = bg_sec.child(empty_card(t, "No background runs recorded yet."));
        } else {
            for run in detail.background_runs.iter().take(10) {
                let header = format!(
                    "{} · {} · {}",
                    format_run_kind(run.kind),
                    format_timestamp(run.started_at),
                    if run.ok { "OK" } else { "Failed" }
                );
                bg_sec = bg_sec.child(
                    card(t)
                        .p_2()
                        .gap_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(header))
                        .when(!run.summary.trim().is_empty(), |ui| {
                            ui.child(muted(t, run.summary.clone()))
                        }),
                );
            }
        }
        container.child(bg_sec)
    }

    fn render_triggers_waits_tab(
        &self,
        mut container: Div,
        detail: &BotDetail,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.theme;
        let size = self.config.ui.size;

        let mut trig_sec = col().child(section_heading(size, "Recurring triggers"));
        if detail.triggers.is_empty() {
            trig_sec = trig_sec.child(empty_card(t, "No recurring triggers configured."));
        } else {
            for trig in &detail.triggers {
                let mut badges = wrap_row()
                    .child(badge(
                        size,
                        t.active,
                        t.foreground,
                        format_schedule(&trig.schedule),
                    ))
                    .child(badge(
                        size,
                        t.active,
                        t.foreground,
                        if trig.enabled { "Enabled" } else { "Paused" },
                    ));
                if let Some(pre) = trig.precheck.as_deref().filter(|s| !s.trim().is_empty()) {
                    badges = badges.child(badge(
                        size,
                        t.primary_wash(),
                        t.foreground,
                        format!("Precheck: {pre}"),
                    ));
                }
                trig_sec = trig_sec.child(
                    card(t)
                        .child(
                            between_row()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(trig.name.clone()),
                                )
                                .child(
                                    wrap_row()
                                        .child(self.coord_button(
                                            format!("coord-trigger-toggle-{}", trig.id),
                                            if trig.enabled { "Pause" } else { "Enable" },
                                            CoordinatorAction::ToggleTrigger(trig.id),
                                            false,
                                            busy,
                                            cx,
                                        ))
                                        .child(self.coord_button(
                                            format!("coord-trigger-delete-{}", trig.id),
                                            "Delete",
                                            CoordinatorAction::DeleteTrigger(trig.id),
                                            false,
                                            busy,
                                            cx,
                                        )),
                                ),
                        )
                        .child(badges)
                        .child(muted(t, trig.prompt.clone())),
                );
            }
        }
        container = container.child(trig_sec);

        let mut waits_sec = col().child(section_heading(size, "Active one-shot waits"));
        if detail.waits.is_empty() {
            waits_sec = waits_sec.child(empty_card(t, "No active waits."));
        } else {
            for wait in &detail.waits {
                let mut meta = format_wait_kind(&wait.kind);
                if let Some(deadline) = wait.deadline_at {
                    meta.push_str(&format!(" · Deadline {}", format_timestamp(deadline)));
                }
                if let Some(num) = wait.item_number {
                    meta.push_str(&format!(" · Item #{num}"));
                }
                waits_sec = waits_sec.child(
                    card(t)
                        .child(
                            between_row()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(wait.name.clone()),
                                )
                                .child(self.coord_button(
                                    format!("coord-wait-cancel-{}", wait.id),
                                    "Cancel",
                                    CoordinatorAction::CancelWait(wait.id),
                                    false,
                                    busy,
                                    cx,
                                )),
                        )
                        .child(muted(t, meta))
                        .child(div().child(wait.prompt.clone())),
                );
            }
        }
        container.child(waits_sec)
    }
}
