//! Settings > Voice > Transcription: the cloud provider that writes down
//! what is said in voice mode. The desktop has no recognizer of its own,
//! so without a saved one the speaking voice's provider serves when it
//! also transcribes.
mod probe;

use super::*;
use crate::voice::transcribe::{self, TranscriptionAccount, TranscriptionProvider};
pub(super) use probe::Probe;

pub(in crate::settings_window) struct Transcription {
    pub(super) provider: TranscriptionProvider,
    pub(super) saved: Option<TranscriptionAccount>,
    pub(super) key: Entity<SearchInput>,
    pub(super) model: Entity<SearchInput>,
    pub(super) address: Entity<SearchInput>,
    /// The spoken language's code, empty to let the provider detect it.
    pub(super) language: Entity<SearchInput>,
    pub(super) notice: String,
    /// Transcription models the last Discover found at the compatible
    /// service's address, offered first in the model combobox.
    pub(super) discovered: Vec<String>,
    /// Bumped whenever the service under the editor changes — a provider
    /// switch or a new address — so a Discover reply that left for the old
    /// one never lands over the new one's list.
    pub(super) epoch: usize,
    /// The record-and-transcribe test the Test button runs.
    pub(super) probe: Probe,
    /// Counts test runs, so a result whose run was cancelled is dropped.
    pub(super) probe_run: usize,
    /// Keeps the address field's subscription alive for the page's lifetime.
    _address_changed: Subscription,
}

impl Transcription {
    pub(super) fn new(cx: &mut Context<SettingsWindow>) -> Self {
        let key = cx.new(|cx| {
            let mut key = SearchInput::new(cx);
            key.set_masked(true, cx);
            key.set_placeholder(&fl!("settings-voice-api-key"), cx);
            key
        });
        let address = cx.new(|cx| {
            let mut address = SearchInput::new(cx);
            address.set_placeholder_with(|| fl!("settings-voice-transcription-address-hint"), cx);
            address
        });
        // A new address is a new server: what Discover found at the old one
        // is no longer on offer, and a reply still in flight must not land.
        let _address_changed = cx.subscribe(&address, |this, _, _: &Changed, _| {
            let state = &mut this.voice.transcription;
            state.epoch += 1;
            state.discovered.clear();
        });
        let language = cx.new(|cx| {
            let mut language = SearchInput::new(cx);
            language.set_label(&fl!("settings-voice-transcription-language"), cx);
            language.set_placeholder_with(|| fl!("settings-voice-transcription-language-hint"), cx);
            language
        });
        Self {
            provider: TranscriptionProvider::OpenAI,
            saved: None,
            key,
            model: cx.new(SearchInput::new),
            address,
            language,
            notice: String::new(),
            discovered: Vec::new(),
            epoch: 0,
            probe: Probe::Idle,
            probe_run: 0,
            _address_changed,
        }
    }

    /// Forgets what the closed editor held: the key, a running test, and a
    /// Discover reply still in flight.
    pub(super) fn clear(&mut self, cx: &mut Context<SettingsWindow>) {
        self.key.update(cx, |field, cx| field.clear(cx));
        self.cancel_probe();
        self.epoch += 1;
    }
}

/// The models the combobox offers for `provider`: for a compatible service,
/// the transcription models Discover found there first, then the provider's
/// suggestions, each once.
pub(super) fn model_options(provider: TranscriptionProvider, discovered: &[String]) -> Vec<String> {
    let found = match provider {
        TranscriptionProvider::Compatible => discovered,
        _ => &[],
    };
    let mut options: Vec<String> = Vec::new();
    for id in found
        .iter()
        .map(String::as_str)
        .chain(provider.model_choices().iter().copied())
    {
        if !options.iter().any(|option| option == id) {
            options.push(id.to_owned());
        }
    }
    options
}

/// The short report Discover leaves in the editor's notice.
fn discovery_summary(found: &voice::discover::Discovery) -> String {
    let written: Vec<&str> = found
        .models
        .iter()
        .filter(|model| model.transcribe)
        .map(|model| model.id.as_str())
        .collect();
    if found.models.is_empty() {
        fl!("settings-voice-discover-no-models")
    } else if written.is_empty() {
        fl!(
            "settings-voice-transcription-discover-none",
            count = found.models.len()
        )
    } else {
        fl!(
            "settings-voice-discover-transcription",
            models = written.join(", ")
        )
    }
}

fn icon(provider: TranscriptionProvider) -> &'static str {
    match provider {
        TranscriptionProvider::OpenAI | TranscriptionProvider::Compatible => "codex",
        TranscriptionProvider::Groq => "groq",
        TranscriptionProvider::Deepgram => "deepgram",
        TranscriptionProvider::ElevenLabs => "elevenlabs",
        TranscriptionProvider::Mistral => "mistral",
        TranscriptionProvider::Google => "vertexai",
    }
}

impl SettingsWindow {
    /// The account voice mode would use when none is saved.
    fn derived_transcription(&self) -> Option<TranscriptionAccount> {
        self.voice.saved.as_ref().and_then(transcribe::derived)
    }

    /// The transcription account currently in effect: the saved one, else
    /// derived from the speaking voice when its provider also transcribes.
    pub(super) fn active_transcription(&self) -> Option<TranscriptionAccount> {
        self.voice
            .transcription
            .saved
            .clone()
            .or_else(|| self.derived_transcription())
    }

    pub(super) fn show_transcribers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .voice
            .transcription
            .saved
            .as_ref()
            .and_then(|a| {
                TranscriptionProvider::ALL
                    .iter()
                    .position(|p| *p == a.provider)
            })
            .unwrap_or(0);
        self.voice.visibility.set(true, crate::motion::now(), false);
        self.voice.sheet = Sheet::Transcribers(current);
        self.voice.transcription.notice.clear();
        self.voice.transcription.cancel_probe();
        self.dropdown = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Opens `provider`'s editor with the saved account's details for it,
    /// else the speaking voice's key when it is an account with the same
    /// provider.
    pub(super) fn select_transcriber(
        &mut self,
        provider: TranscriptionProvider,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.voice.transcription;
        state.provider = provider;
        state.notice.clear();
        state.discovered.clear();
        state.epoch += 1;
        state.cancel_probe();
        let saved = state.saved.clone().filter(|a| a.provider == provider);
        let (key, model, address, language) = match &saved {
            Some(saved) => (
                saved.key.expose().to_owned(),
                if saved.model == provider.default_model() {
                    String::new()
                } else {
                    saved.model.clone()
                },
                saved.address.clone().unwrap_or_default(),
                saved.language().unwrap_or_default().to_owned(),
            ),
            None => (
                self.voice
                    .saved
                    .as_ref()
                    .filter(|a| TranscriptionProvider::speaking(a.provider) == Some(provider))
                    .map(|a| a.key.expose().to_owned())
                    .unwrap_or_default(),
                String::new(),
                String::new(),
                String::new(),
            ),
        };
        let state = &self.voice.transcription;
        state.key.update(cx, |field, cx| {
            field.set_placeholder(
                &if provider.needs_address() {
                    fl!("settings-voice-api-key-optional")
                } else {
                    fl!("settings-voice-api-key")
                },
                cx,
            );
            field.set_text_at(&key, key.len(), cx)
        });
        state.model.update(cx, |field, cx| {
            field.set_label(&fl!("settings-voice-transcription-model"), cx);
            field.set_placeholder(provider.default_model(), cx);
            field.set_text_at(&model, model.len(), cx);
        });
        // Quiet: restoring the saved address is the owner syncing the field,
        // and the switch above already dropped what Discover had found.
        state
            .address
            .update(cx, |field, cx| field.set_text_quiet(&address, cx));
        state.language.update(cx, |field, cx| {
            field.set_text_at(&language, language.len(), cx)
        });
        self.voice.sheet = Sheet::Transcriber;
        cx.notify();
    }

    /// The account the editor's fields describe.
    pub(super) fn edited_transcription(&self, cx: &App) -> TranscriptionAccount {
        let state = &self.voice.transcription;
        let provider = state.provider;
        let model = state.model.read(cx).text().trim();
        let language = state.language.read(cx).text().trim();
        TranscriptionAccount {
            provider,
            model: if model.is_empty() {
                provider.default_model().to_owned()
            } else {
                model.to_owned()
            },
            key: SecretString::from(state.key.read(cx).text().trim()).into(),
            address: provider
                .needs_address()
                .then(|| state.address.read(cx).text().trim().to_owned()),
            language: (!language.is_empty()).then(|| language.to_owned()),
        }
    }

    fn save_transcription(&mut self, disconnect: bool, cx: &mut Context<Self>) {
        let account = (!disconnect).then(|| self.edited_transcription(cx));
        if account.as_ref().is_some_and(|a| !a.valid()) {
            self.voice.transcription.notice = voice::Error::TranscriptionInvalid.to_string();
            cx.notify();
            return;
        }
        self.voice.busy = true;
        self.voice.transcription.notice.clear();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            transcribe::save(account.as_ref())?;
            Ok::<_, voice::Error>(account)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            // Even when Settings closed meanwhile, the chat composer's
            // microphone follows what is saved.
            if result.is_ok() {
                cx.update(voice::setup::refresh);
            }
            let _ = this.update(cx, |this, cx| {
                this.voice.busy = false;
                match result {
                    Ok(account) => {
                        this.voice.transcription.saved = account;
                        this.dismiss_voice_sheet(cx);
                    }
                    Err(error) => this.voice.transcription.notice = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks the compatible service at the address which models it serves, so
    /// the combobox offers the transcription models it actually has.
    pub(super) fn discover_transcription_models(&mut self, cx: &mut Context<Self>) {
        let account = self.edited_transcription(cx);
        self.voice.busy = true;
        self.voice.transcription.notice.clear();
        cx.notify();
        let epoch = self.voice.transcription.epoch;
        let job = cx
            .background_executor()
            .spawn(async move { voice::discover::discover_transcription(&account) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice.busy = false;
                let state = &mut this.voice.transcription;
                // The service changed while this was in flight; what it
                // found belongs to the old one.
                if state.epoch == epoch {
                    match result {
                        Ok(found) => {
                            state.notice = discovery_summary(&found);
                            state.discovered = found
                                .models
                                .into_iter()
                                .filter(|model| model.transcribe)
                                .map(|model| model.id)
                                .collect();
                        }
                        Err(error) => state.notice = error.to_string(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fills the model field with the combobox's `index`th option.
    pub(in crate::settings_window) fn pick_transcription_model(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let state = &self.voice.transcription;
        if let Some(id) = model_options(state.provider, &state.discovered).get(index) {
            state
                .model
                .update(cx, |field, cx| field.set_text_at(id, id.len(), cx));
        }
        cx.notify();
    }

    /// The model field as an editable combobox: type a model id, or pick a
    /// suggested or discovered one.
    fn transcription_model_combobox(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::settings_window::inputs::DropdownField;
        let field = DropdownField::TranscriptionModel;
        let state = &self.voice.transcription;
        let options = model_options(state.provider, &state.discovered);
        let typed = state.model.read(cx).text().trim();
        let current = if typed.is_empty() {
            state.provider.default_model()
        } else {
            typed
        };
        let selected = options.iter().position(|id| id == current).unwrap_or(0);
        let enabled = !self.voice.busy && !options.is_empty();
        let options: Vec<SharedString> = options.into_iter().map(Into::into).collect();
        let view = cx.entity().downgrade();
        let (opener, picker) = (view.clone(), view.clone());
        crate::dropdown::combobox(
            &self.theme,
            "voice-transcription-model-combo",
            state.model.clone(),
            enabled,
            self.dropdown
                .as_ref()
                .filter(|d| d.field == field)
                .map(|d| &d.list),
            move |window, cx| {
                let _ = opener.update(cx, |this, cx| {
                    this.open_dropdown(field, options.clone(), selected, window, cx)
                });
            },
            move |index, window, cx| {
                let _ = picker.update(cx, |this, cx| {
                    this.pick_dropdown(field, index, cx);
                    window.focus(&this.focus, cx);
                });
            },
            move |window, cx| {
                let _ = view.update(cx, |this, cx| this.close_dropdown(window, cx));
            },
        )
    }

    /// The section's card on the Voice page, below the speaking voice.
    pub(super) fn render_transcription(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let state = &self.voice.transcription;
        let derived = self.derived_transcription();
        let has_active = state.saved.is_some() || derived.is_some();
        let (description, pill) = match (&state.saved, derived.as_ref()) {
            (Some(saved), _) => {
                let description = match saved.language() {
                    Some(language) => fl!(
                        "settings-voice-transcription-summary-lang",
                        provider = saved.provider.name(),
                        model = saved.model.as_str(),
                        language = language
                    ),
                    None => fl!(
                        "settings-voice-transcription-summary-auto",
                        provider = saved.provider.name(),
                        model = saved.model.as_str()
                    ),
                };
                let pill = crate::settings_window::providers::status_pill(
                    theme,
                    fl!("settings-voice-status-ready"),
                    theme.palette[2],
                );
                (description, pill)
            }
            (None, Some(derived)) => (
                fl!(
                    "settings-voice-transcription-derived",
                    provider = derived.provider.name()
                ),
                crate::settings_window::providers::status_pill(
                    theme,
                    fl!("settings-voice-status-derived"),
                    theme.palette[4],
                ),
            ),
            (None, None) => (
                fl!("settings-voice-transcription-lead"),
                crate::settings_window::providers::status_pill(
                    theme,
                    fl!("settings-voice-status-none"),
                    theme.muted,
                ),
            ),
        };
        let idle = !self.voice.busy;
        let narrow = self.viewport_width - self.navigation_width.width(self.viewport_width) < 600.;
        let mut row = ui::row(
            theme,
            "voice-transcription",
            fl!("settings-voice-transcription-provider"),
        )
        .description(description)
        .last()
        .control(pill);
        if narrow {
            row = row.stacked();
        }
        if has_active {
            row = row.control(self.quick_probe_button(cx));
        }
        let change_label = if has_active {
            fl!("settings-voice-change")
        } else {
            fl!("settings-voice-setup")
        };
        row = row.control(
            ui::button(theme, "voice-transcription-change", change_label, idle).when(idle, |b| {
                b.on_click(cx.listener(|this, _, window, cx| this.show_transcribers(window, cx)))
            }),
        );
        div()
            .flex()
            .flex_col()
            .child(ui::section(
                theme,
                &fl!("settings-voice-transcription"),
                None,
            ))
            .child(ui::card(theme).child(row))
            .when_some(
                (!self.voice.visibility.is_open())
                    .then(|| self.probe_status())
                    .flatten(),
                |p, status| p.child(div().mt(px(8.)).child(self.control_note(status))),
            )
            .when(
                !self.voice.visibility.is_open() && !state.notice.is_empty(),
                |p| {
                    p.child(
                        div()
                            .mt(px(8.))
                            .child(self.control_note(state.notice.clone())),
                    )
                },
            )
    }

    pub(super) fn transcription_list(&self, highlight: usize, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        div().children(
            TranscriptionProvider::ALL
                .into_iter()
                .enumerate()
                .map(|(i, provider)| {
                    let current = self
                        .voice
                        .transcription
                        .saved
                        .as_ref()
                        .is_some_and(|a| a.provider == provider);
                    div()
                        .id(("voice-transcriber", i))
                        .debug_selector(move || format!("voice-transcriber-{i}"))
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
                                .path(format!("icons/providers/{}.svg", icon(provider)))
                                .size(px(24.))
                                .text_color(rgb(theme.foreground)),
                        )
                        .child(div().flex_1().child(provider.name()).child(
                            div().text_color(rgb(theme.subtext())).child(
                                if provider.needs_address() {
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
                            cx.listener(move |this, _, _, cx| {
                                this.select_transcriber(provider, cx)
                            }),
                        )
                }),
        )
    }

    pub(super) fn transcription_editor(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let state = &self.voice.transcription;
        let provider = state.provider;
        let idle = !self.voice.busy;
        let can_disconnect = idle && state.saved.as_ref().is_some_and(|a| a.provider == provider);
        // Discover needs an address to ask; the button stays dim without one.
        let address_ready = idle && !state.address.read(cx).text().trim().is_empty();
        let realtime = provider.realtime_models();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(provider.needs_address(), |page| {
                page.child(
                    ui::row(
                        theme,
                        "voice-transcription-address",
                        fl!("settings-voice-transcription-address"),
                    )
                    .control(div().w(px(220.)).child(state.address.clone())),
                )
                .child(
                    // Wrapped so the button keeps its content width.
                    div().flex().child(
                        ui::button(
                            theme,
                            "voice-transcription-discover",
                            fl!("settings-voice-discover"),
                            address_ready,
                        )
                        .when(address_ready, |button| {
                            button.on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.discover_transcription_models(cx)
                                }),
                            )
                        }),
                    ),
                )
            })
            .child(
                ui::row(
                    theme,
                    "voice-transcription-key",
                    if provider.needs_address() {
                        fl!("settings-voice-api-key-optional")
                    } else {
                        fl!("settings-voice-api-key")
                    },
                )
                .control(div().w(px(220.)).child(state.key.clone())),
            )
            .when(provider == TranscriptionProvider::ElevenLabs, |page| {
                let id = voice::looks_like_elevenlabs_id(state.key.read(cx).text());
                page.when(id, |page| {
                    page.child(
                        div()
                            .text_color(rgb(theme.palette[3]))
                            .child(fl!("settings-voice-elevenlabs-not-id")),
                    )
                })
                .child(
                    self.control_note(fl!("settings-voice-transcription-elevenlabs-permissions")),
                )
            })
            .child(
                ui::row(
                    theme,
                    "voice-transcription-model",
                    fl!("settings-voice-transcription-model"),
                )
                .control(
                    div()
                        .w(px(220.))
                        .child(self.transcription_model_combobox(cx)),
                ),
            )
            .when(!realtime.is_empty(), |page| {
                page.child(self.control_note(fl!(
                    "settings-voice-transcription-realtime-note",
                    models = realtime.join(", ")
                )))
            })
            .child(
                ui::row(
                    theme,
                    "voice-transcription-language",
                    fl!("settings-voice-transcription-language"),
                )
                .control(div().w(px(220.)).child(state.language.clone())),
            )
            .when(provider.needs_address(), |page| {
                page.child(self.control_note(fl!("settings-voice-transcription-compatible-note")))
            })
            .child(self.control_note(fl!(
                "settings-voice-transcription-footer",
                provider = provider.name()
            )))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        ui::button(
                            theme,
                            "voice-transcription-save",
                            fl!("settings-voice-transcription-save"),
                            idle,
                        )
                        .when(idle, |b| {
                            b.on_click(
                                cx.listener(|this, _, _, cx| this.save_transcription(false, cx)),
                            )
                        }),
                    )
                    .child(self.probe_button(cx))
                    .child(
                        ui::button(
                            theme,
                            "voice-transcription-disconnect",
                            fl!("settings-voice-disconnect"),
                            can_disconnect,
                        )
                        .when(can_disconnect, |b| {
                            b.on_click(
                                cx.listener(|this, _, _, cx| this.save_transcription(true, cx)),
                            )
                        }),
                    ),
            )
            .when_some(self.probe_status(), |page, status| {
                page.child(self.control_note(status))
            })
            .child(self.control_note(state.notice.clone()))
    }
}
