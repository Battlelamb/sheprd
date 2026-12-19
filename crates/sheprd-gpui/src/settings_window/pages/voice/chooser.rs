use super::*;
use crate::voice::transcribe::TranscriptionProvider;

impl SettingsWindow {
    fn show_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .voice
            .saved
            .as_ref()
            .and_then(|a| Provider::ALL.iter().position(|p| *p == a.provider))
            .unwrap_or(0);
        self.voice.visibility.set(true, crate::motion::now(), false);
        self.voice.sheet = Sheet::List(current);
        self.voice.notice.clear();
        self.voice.transcription.cancel_probe();
        self.dropdown = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(in crate::settings_window) fn voice_sheet_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let sheet = self.voice.sheet;
        if !self.voice.visibility.is_open() || self.dropdown.is_some() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            if !self.voice.busy {
                self.dismiss_voice_sheet(cx);
                window.focus(&self.focus, cx);
            }
        } else if let Some((index, count, list)) = match sheet {
            Sheet::List(index) => Some((index, Provider::ALL.len(), Sheet::List as fn(_) -> _)),
            Sheet::Transcribers(index) => Some((
                index,
                TranscriptionProvider::ALL.len(),
                Sheet::Transcribers as fn(_) -> _,
            )),
            Sheet::Account | Sheet::Transcriber => None,
        } {
            match key {
                "up" => self.voice.sheet = list((index + count - 1) % count),
                "down" => self.voice.sheet = list((index + 1) % count),
                "tab" => {
                    self.voice.sheet = list(
                        (index
                            + if event.keystroke.modifiers.shift {
                                count - 1
                            } else {
                                1
                            })
                            % count,
                    )
                }
                "enter" | "space" => match sheet {
                    Sheet::Transcribers(_) => {
                        self.select_transcriber(TranscriptionProvider::ALL[index], cx)
                    }
                    _ => self.select_provider(Provider::ALL[index], cx),
                },
                _ => return false,
            }
        } else {
            return false;
        }
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        true
    }

    pub(in crate::settings_window) fn render_voice(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let idle = !self.voice.busy;
        let saved = self.voice.saved.as_ref();
        let narrow = self.viewport_width - self.navigation_width.width(self.viewport_width) < 600.;
        let (description, pill) = match saved {
            Some(account) => {
                let voice_name = voice::choices(account.provider)
                    .into_iter()
                    .find(|choice| choice.voice_id == account.voice)
                    .map(|choice| choice.name)
                    .unwrap_or_else(|| account.voice.clone());
                let description = if account.provider.needs_address() {
                    fl!(
                        "settings-voice-speaking-summary-custom",
                        provider = account.provider.name(),
                        model = account.model(),
                        voice = voice_name
                    )
                } else {
                    fl!(
                        "settings-voice-speaking-summary",
                        provider = account.provider.name(),
                        voice = voice_name
                    )
                };
                let pill = crate::settings_window::providers::status_pill(
                    theme,
                    fl!("settings-voice-status-connected"),
                    theme.palette[2],
                );
                (description, pill)
            }
            None => (
                fl!("settings-voice-speaking-empty"),
                crate::settings_window::providers::status_pill(
                    theme,
                    fl!("settings-voice-status-not-set"),
                    theme.muted,
                ),
            ),
        };
        let mut speech_row = ui::row(theme, "voice-provider", fl!("settings-voice-provider"))
            .description(description)
            .control(pill);
        if narrow {
            speech_row = speech_row.stacked();
        }
        if saved.is_some() {
            let probing = !matches!(self.voice.transcription.probe, transcription::Probe::Idle);
            let preview_enabled = idle && !probing;
            let preview = if self.voice.previewing {
                ui::button(
                    theme,
                    "voice-quick-preview",
                    fl!("settings-voice-stop"),
                    true,
                )
                .on_click(|_, _, _| voice::Session::stop_preview())
            } else {
                ui::button(
                    theme,
                    "voice-quick-preview",
                    fl!("settings-voice-preview"),
                    preview_enabled,
                )
                .when(preview_enabled, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.preview_saved_voice(cx)))
                })
            };
            speech_row = speech_row.control(preview);
        } else {
            speech_row = speech_row.last();
        }
        let change_label = if saved.is_some() {
            fl!("settings-voice-change")
        } else {
            fl!("settings-voice-setup")
        };
        speech_row = speech_row.control(
            ui::button(theme, "voice-change", change_label, idle).when(idle, |b| {
                b.on_click(cx.listener(|this, _, window, cx| this.show_providers(window, cx)))
            }),
        );
        let mut speaking_card = ui::card(theme).child(speech_row);
        if let Some(account) = saved {
            let (handoff_desc, handoff_value) = if account.provider.pairable() {
                (
                    fl!("settings-voice-handoff-auto-description"),
                    fl!("settings-voice-handoff-auto"),
                )
            } else {
                (
                    fl!("settings-voice-handoff-local-description"),
                    fl!("settings-voice-handoff-local"),
                )
            };
            speaking_card = speaking_card.child(
                ui::row(theme, "voice-handoff", fl!("settings-voice-handoff"))
                    .description(handoff_desc)
                    .last()
                    .control(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(theme.subtext()))
                            .child(handoff_value),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(ui::section(theme, &fl!("settings-voice-speaking"), None))
            .child(speaking_card)
            .when(
                !self.voice.visibility.is_open() && !self.voice.notice.is_empty(),
                |p| {
                    p.child(
                        div()
                            .mt(px(8.))
                            .child(self.control_note(self.voice.notice.clone())),
                    )
                },
            )
            .child(self.render_transcription(cx))
            .child(
                div()
                    .mt(px(12.))
                    .child(self.control_note(fl!("settings-voice-wispr"))),
            )
    }

    pub(in crate::settings_window) fn voice_sheet(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let toggle = self.voice.visibility;
        let now = crate::motion::now();
        if self.section != crate::settings_window::Section::Voice
            || !toggle.is_open() && (cfg!(test) || !toggle.moving(now))
        {
            return None;
        }
        if !cfg!(test) && toggle.moving(now) {
            window.request_animation_frame();
        }
        let shown = if cfg!(test) { 1. } else { toggle.shown(now) };
        let sheet = self.voice.sheet;
        let theme = &self.theme;
        let title = match sheet {
            Sheet::List(_) => fl!("settings-voice-providers"),
            Sheet::Account => self.voice.provider.name().to_owned(),
            Sheet::Transcribers(_) => fl!("settings-voice-transcription-providers"),
            Sheet::Transcriber => self.voice.transcription.provider.name().to_owned(),
        };
        let idle = !self.voice.busy;
        let panel = div()
            .id("voice-sheet")
            .role(Role::Dialog)
            .aria_label(title.clone())
            .relative()
            .occlude()
            .w_full()
            .max_w(px(490.))
            .mb(px(-22. * (1. - shown)))
            .opacity(shown)
            .max_h_full()
            .overflow_y_scroll()
            .p(px(16.))
            .rounded_t(px(14.))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(12.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(16.))
                            .child(title),
                    )
                    .child(
                        ui::button(
                            theme,
                            "voice-sheet-close",
                            fl!("settings-voice-close"),
                            idle,
                        )
                        .when(idle, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_voice_sheet(cx);
                                window.focus(&this.focus, cx);
                            }))
                        }),
                    ),
            );
        let panel = match sheet {
            Sheet::Account => panel.child(self.voice_editor(cx)),
            Sheet::Transcriber => panel.child(self.transcription_editor(cx)),
            Sheet::Transcribers(highlight) => panel.child(self.transcription_list(highlight, cx)),
            Sheet::List(highlight) => {
                panel.children(Provider::ALL.into_iter().enumerate().map(|(i, provider)| {
                    let icon = match provider {
                        Provider::OpenAI | Provider::Custom => "codex",
                        Provider::ElevenLabs => "elevenlabs",
                        Provider::Deepgram => "deepgram",
                        Provider::OpenRouter => "openrouter",
                        Provider::Gemini => "gemini",
                    };
                    let current = self
                        .voice
                        .saved
                        .as_ref()
                        .is_some_and(|a| a.provider == provider);
                    div()
                        .id(("voice-option", i))
                        .debug_selector(move || format!("voice-option-{i}"))
                        .role(Role::Button)
                        .aria_label(provider.name())
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .mb(px(3.))
                        .p(px(9.))
                        .rounded(px(8.))
                        .when(highlight == i, |b| b.bg(rgb(theme.active)))
                        .hover(|s| s.bg(rgb(theme.active)))
                        .child(
                            svg()
                                .path(format!("icons/providers/{icon}.svg"))
                                .size(px(24.))
                                .text_color(rgb(theme.foreground)),
                        )
                        .child(div().flex_1().child(provider.name()).child(
                            div().text_color(rgb(theme.subtext())).child(
                                if provider == Provider::OpenRouter {
                                    fl!("settings-voice-sign-in-or-key")
                                } else if provider.needs_address() {
                                    fl!("settings-voice-key-and-address")
                                } else {
                                    fl!("settings-voice-api-key")
                                },
                            ),
                        ))
                        .child(if current {
                            fl!("settings-voice-in-use")
                        } else {
                            "›".into()
                        })
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.select_provider(provider, cx)),
                        )
                }))
            }
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .id("voice-sheet-scrim")
                        .absolute()
                        .inset_0()
                        .bg(rgb(0).opacity(0.34 * shown))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if !this.voice.busy {
                                this.dismiss_voice_sheet(cx);
                                window.focus(&this.focus, cx);
                            }
                        })),
                )
                .child(panel),
        )
    }
}
