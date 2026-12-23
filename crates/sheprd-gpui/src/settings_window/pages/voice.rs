mod chooser;
mod transcription;

use super::{SettingsWindow, ui};
use crate::{
    i18n::fl,
    search_input::{Changed, SearchInput},
    voice::{self, Account, Provider},
};
use gpui::{prelude::*, *};
use secrecy::SecretString;

pub(in crate::settings_window) struct VoicePage {
    provider: Provider,
    saved: Option<Account>,
    sheet: Sheet,
    visibility: crate::motion::Toggle,
    key: Entity<SearchInput>,
    voice: Entity<SearchInput>,
    /// The service's address, for a provider at one of the user's own.
    address: Entity<SearchInput>,
    model: Entity<SearchInput>,
    verifier: Option<SecretString>,
    choices: Vec<voice::Choice>,
    /// Models the last Discover found, so the model combobox can offer the ones
    /// this server actually serves. The TTS dialog filters these to speech.
    discovered_models: Vec<voice::discover::FoundModel>,
    notice: String,
    busy: bool,
    /// True while the voice list is being re-queried for the model just chosen,
    /// so the voice combobox stays disabled until the new list arrives.
    refreshing_voices: bool,
    /// Counts the voice-list queries so far, so an answer to a superseded
    /// model can never land over the newest one's.
    model_queries: usize,
    /// Bumped whenever the account under the picker changes — a provider
    /// switch or a new address — so a discovery reply that left with the
    /// old account can never land over the new one's lists.
    account_epoch: usize,
    /// Holds the subscription of the model field alive for the page's
    /// lifetime: typing there re-asks which voices the typed model serves.
    _model_typing: Subscription,
    /// Holds the subscription of the address field alive for the same
    /// reason: a new address is a new server, and pending replies of the
    /// old one must not land.
    _address_changed: Subscription,
    previewing: bool,
    transcription: transcription::Transcription,
}

#[derive(Clone, Copy, PartialEq)]
enum Sheet {
    List(usize),
    Account,
    /// The transcription providers, with the highlighted one.
    Transcribers(usize),
    Transcriber,
}

impl VoicePage {
    pub(in crate::settings_window) fn new(cx: &mut Context<SettingsWindow>) -> Self {
        let key = cx.new(|cx| {
            let mut key = SearchInput::new(cx);
            key.set_masked(true, cx);
            key.set_placeholder(&fl!("settings-voice-api-key"), cx);
            key
        });
        let model = cx.new(SearchInput::new);
        // Typing a model re-asks which voices it serves. Subscribe to
        // `Changed`, not `observe`: a click or the owner's quiet sync
        // notifies too, and those must not drop the voice the field holds.
        let _model_typing = cx.subscribe(&model, |this, _, _: &Changed, cx| this.model_typed(cx));
        let address = cx.new(|cx| {
            let mut address = SearchInput::new(cx);
            address.set_placeholder_with(|| fl!("settings-voice-address-hint"), cx);
            address
        });
        // A new address is a new server: a discovery reply that left under
        // the old one must never land over this account's lists.
        let _address_changed = cx.subscribe(&address, |this, _, _: &Changed, _| {
            this.voice.account_epoch += 1;
        });
        Self {
            provider: Provider::OpenAI,
            saved: None,
            sheet: Sheet::List(0),
            visibility: Default::default(),
            key,
            voice: cx.new(|cx| {
                let mut voice = SearchInput::new(cx);
                // The shared default placeholder names themes; this field is
                // about voices.
                voice.set_placeholder_with(|| fl!("settings-voice-search-hint"), cx);
                voice
            }),
            address,
            model,
            verifier: None,
            choices: voice::choices(Provider::OpenAI),
            discovered_models: Vec::new(),
            notice: String::new(),
            busy: false,
            refreshing_voices: false,
            model_queries: 0,
            account_epoch: 0,
            _model_typing,
            _address_changed,
            previewing: false,
            transcription: transcription::Transcription::new(cx),
        }
    }
}

/// Opens Settings at Voice, as voice mode does when no provider writes
/// down what is said.
pub(crate) fn open(source: WeakEntity<crate::SheprdWindow>, cx: &mut App) {
    crate::settings_window::open(source, cx);
    crate::settings_window::open::once_open(
        |view, window, cx| {
            view.select_section(crate::settings_window::Section::Voice, window, cx);
        },
        cx,
    );
}

impl SettingsWindow {
    fn select_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        // A different account: a discovery reply in flight belonged to the
        // old one and must not land over these lists, and nothing is
        // querying for this one yet, so the picker is free.
        self.voice.account_epoch += 1;
        self.voice.refreshing_voices = false;
        self.voice.provider = provider;
        self.voice.choices = voice::choices(provider);
        self.voice.verifier = None;
        self.voice.key.update(cx, |field, cx| {
            field.clear(cx);
            field.set_placeholder(&fl!("settings-voice-api-key"), cx);
        });
        self.voice.voice.update(cx, |field, cx| {
            field.set_label(&fl!("settings-voice-id"), cx)
        });
        // A server of the user's own defines which voices exist, so Custom
        // starts empty rather than with an invented default like "alloy"
        // that the chosen model may not serve. Discover and the per-model
        // refresh fill in what the server lists; the field stays typeable.
        let id = match provider {
            Provider::Custom => "",
            other => other.default_voice(),
        };
        self.voice
            .voice
            .update(cx, |field, cx| field.set_text_at(id, id.len(), cx));
        if let Some(saved) = &self.voice.saved
            && saved.provider == provider
        {
            self.voice.key.update(cx, |f, cx| {
                f.set_text_at(saved.key.expose(), saved.key.expose().len(), cx)
            });
            self.voice.voice.update(cx, |f, cx| {
                f.set_text_at(&saved.voice, saved.voice.len(), cx)
            });
            let model = saved.model.clone().unwrap_or_default();
            let address = saved.address.clone().unwrap_or_default();
            self.voice.model.update(cx, |field, cx| {
                field.set_placeholder(Provider::CUSTOM_MODEL, cx);
                // Quiet: restoring the saved account is the owner syncing
                // the field, and a `Changed` here would drop the saved voice
                // set just above and re-ask what the refresh below asks.
                field.set_text_quiet(&model, cx);
            });
            // Quiet, as the model above: GPUI queues a field's `Changed`
            // until the outermost update returns, so a loud restore would
            // bump the account epoch after `refresh_voices` below captured
            // it, and the saved server's own answer would be discarded,
            // leaving the picker empty. The switch above already invalidated
            // whatever was in flight.
            self.voice
                .address
                .update(cx, |f, cx| f.set_text_quiet(&address, cx));
            // The saved server knows its own voices: ask it right away which
            // the saved model serves, so the combobox lists them without
            // another Discover. An unreachable server leaves the list as
            // `choices` set it, and the field stays typeable.
            if provider.needs_address() {
                self.refresh_voices(cx);
            }
        } else {
            self.voice.model.update(cx, |field, cx| {
                field.set_placeholder(Provider::CUSTOM_MODEL, cx);
                // Quiet, as above: switching providers syncs the field, and
                // a `Changed` here would re-ask while the address the next
                // line clears is still in it.
                field.set_text_quiet("", cx);
            });
            self.voice.address.update(cx, |field, cx| field.clear(cx));
        }
        self.voice.notice.clear();
        self.voice.sheet = Sheet::Account;
        cx.notify();
    }

    pub(in crate::settings_window) fn dismiss_voice_sheet(&mut self, cx: &mut Context<Self>) {
        self.voice
            .visibility
            .set(false, crate::motion::now(), false);
        self.voice.verifier = None;
        self.voice.key.update(cx, |field, cx| field.clear(cx));
        self.voice.transcription.clear(cx);
        if self.voice.previewing {
            voice::Session::stop_preview();
        }
        self.dropdown = None;
        cx.notify();
    }

    pub(in crate::settings_window) fn open_voice(&mut self, cx: &mut Context<Self>) {
        if self.voice.busy {
            return;
        }
        self.voice.busy = true;
        let job = cx
            .background_executor()
            .spawn(async { (voice::load(), voice::transcribe::saved()) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice.busy = false;
                let (speaking, transcription) = result;
                match speaking {
                    Ok(saved) => {
                        this.voice.saved = saved;
                        this.voice.notice.clear();
                    }
                    Err(e) => this.voice.notice = e.to_string(),
                }
                match transcription {
                    Ok(saved) => {
                        this.voice.transcription.saved = saved;
                        this.voice.transcription.notice.clear();
                    }
                    Err(e) => this.voice.transcription.notice = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Previews the saved speaking voice directly from the Voice page without
    /// opening the provider sheet. Refuses to start while a microphone test is
    /// active so speaker playback cannot leak into the recording.
    pub(super) fn preview_saved_voice(&mut self, cx: &mut Context<Self>) {
        if self.voice.busy || !matches!(self.voice.transcription.probe, transcription::Probe::Idle)
        {
            return;
        }
        let Some(account) = self.voice.saved.clone() else {
            return;
        };
        if !account.valid() {
            self.voice.notice = voice::Error::Invalid.to_string();
            cx.notify();
            return;
        }
        self.voice.busy = true;
        self.voice.previewing = true;
        self.voice.notice.clear();
        cx.notify();
        let session = voice::Session::begin(voice::Kind::Preview);
        let job = cx.background_executor().spawn(async move {
            let session = session.as_ref().ok_or(voice::Error::Invalid)?;
            let result = voice::speak(&account, voice::SAMPLE, session);
            if session.cancelled() {
                return Err(voice::Error::Stopped);
            }
            result
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice.busy = false;
                this.voice.previewing = false;
                this.voice.notice = match result {
                    Ok(()) => fl!("settings-voice-previewed"),
                    Err(error) => error.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn voice_action(&mut self, action: ActionKind, cx: &mut Context<Self>) {
        let provider = self.voice.provider;
        let named = provider.needs_address();
        let mut account = Account {
            provider,
            voice: self.voice.voice.read(cx).text().trim().to_owned(),
            key: SecretString::from(self.voice.key.read(cx).text().trim()).into(),
            address: named.then(|| self.voice.address.read(cx).text().trim().to_owned()),
            model: named.then(|| self.voice.model.read(cx).text().trim().to_owned()),
        };
        let verifier = self.voice.verifier.clone();
        self.voice.busy = true;
        self.voice.notice.clear();
        cx.notify();
        self.voice.previewing = action == ActionKind::Preview;
        let session = if self.voice.previewing {
            voice::Session::begin(voice::Kind::Preview)
        } else {
            None
        };
        let job = cx.background_executor().spawn(async move {
            if action == ActionKind::Disconnect {
                voice::save(None)?;
                return Ok(None);
            }
            if !account.valid() {
                return Err(voice::Error::Invalid);
            }
            if action == ActionKind::Authorize {
                let verifier = verifier.ok_or(voice::Error::Invalid)?;
                account.key = voice::exchange(&verifier, account.key.expose())?;
                if !account.valid() {
                    return Err(voice::Error::Invalid);
                }
            }
            match action {
                ActionKind::Preview => {
                    let session = session.as_ref().ok_or(voice::Error::Invalid)?;
                    let result = voice::speak(&account, voice::SAMPLE, session);
                    if session.cancelled() {
                        return Err(voice::Error::Stopped);
                    }
                    result?;
                }
                ActionKind::Save => voice::save(Some(&account))?,
                ActionKind::Authorize | ActionKind::Disconnect => {}
            }
            Ok(Some(account))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            // The speaking voice's key may also transcribe: the chat
            // composer's microphone follows what is saved, even when
            // Settings closed meanwhile.
            if result.is_ok() && matches!(action, ActionKind::Save | ActionKind::Disconnect) {
                cx.update(voice::setup::refresh);
            }
            let _ = this.update(cx, |this, cx| {
                this.voice.busy = false;
                this.voice.previewing = false;
                match result {
                    Ok(Some(account)) => {
                        this.voice.verifier = None;
                        this.voice.key.update(cx, |field, cx| {
                            field.set_placeholder(&fl!("settings-voice-api-key"), cx);
                            field.set_text_at(account.key.expose(), account.key.expose().len(), cx);
                        });
                        this.voice.notice = if action == ActionKind::Save {
                            this.voice.saved = Some(account);
                            this.dismiss_voice_sheet(cx);
                            String::new()
                        } else if action == ActionKind::Authorize {
                            fl!("settings-voice-authorized")
                        } else {
                            fl!("settings-voice-previewed")
                        };
                    }
                    Ok(None) => {
                        this.voice.saved = None;
                        this.dismiss_voice_sheet(cx);
                        this.voice.notice.clear();
                    }
                    Err(error) => this.voice.notice = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_voices(&mut self, cx: &mut Context<Self>) {
        let key = SecretString::from(self.voice.key.read(cx).text().trim()).into();
        self.voice.busy = true;
        let job = cx
            .background_executor()
            .spawn(async move { voice::elevenlabs_voices(&key) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice.busy = false;
                match result {
                    Ok(choices) => this.voice.choices = choices,
                    Err(error) => this.voice.notice = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks the service at the address for the models and voices it serves, so
    /// the user picks ones it actually has instead of guessing names.
    fn discover_models(&mut self, cx: &mut Context<Self>) {
        let provider = self.voice.provider;
        let named = provider.needs_address();
        let account = Account {
            provider,
            voice: self.voice.voice.read(cx).text().trim().to_owned(),
            key: SecretString::from(self.voice.key.read(cx).text().trim()).into(),
            address: named.then(|| self.voice.address.read(cx).text().trim().to_owned()),
            model: named.then(|| self.voice.model.read(cx).text().trim().to_owned()),
        };
        self.voice.busy = true;
        self.voice.notice.clear();
        cx.notify();
        let epoch = self.voice.account_epoch;
        let job = cx
            .background_executor()
            .spawn(async move { voice::discover::discover(&account) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice.busy = false;
                // The account changed while this was in flight; what it
                // found belongs to the old one, not to the lists on screen.
                if this.voice.account_epoch == epoch {
                    match result {
                        Ok(found) => {
                            this.voice.notice = found.summary();
                            this.voice.discovered_models = found.models;
                            if !found.voices.is_empty() {
                                this.voice.choices = found.voices;
                            }
                        }
                        Err(error) => this.voice.notice = error.to_string(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::settings_window) fn pick_voice(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(choice) = self.voice.choices.get(index) {
            self.voice.voice.update(cx, |field, cx| {
                field.set_text_at(&choice.voice_id, choice.voice_id.len(), cx)
            });
        }
        cx.notify();
    }

    /// Fills the model field from the models Discover found, counting only the
    /// ones that can speak — the TTS dialog offers just those. Choosing a model
    /// clears the previous voice, which the new model may not serve, and
    /// refreshes the picker with the voices that model does serve.
    pub(in crate::settings_window) fn pick_model(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(model) = self
            .voice
            .discovered_models
            .iter()
            .filter(|model| model.speech)
            .nth(index)
        {
            let id = model.id.clone();
            // Quiet: picking from the list is the owner syncing the field,
            // and the clear and refresh below are that sync's own doing —
            // a `Changed` from it would run them a second time.
            self.voice
                .model
                .update(cx, |field, cx| field.set_text_quiet(&id, cx));
            self.voice.voice.update(cx, |field, cx| field.clear(cx));
            self.refresh_voices(cx);
        }
        cx.notify();
    }

    /// The user typed in the model field: the voice the field holds may not
    /// be served by the model being typed, so drop it and re-ask which voices
    /// the typed model serves. Every keystroke re-asks; `refresh_voices`
    /// makes sure only the newest answer lands.
    fn model_typed(&mut self, cx: &mut Context<Self>) {
        if !self.voice.provider.needs_address() {
            return;
        }
        self.voice.voice.update(cx, |field, cx| field.clear(cx));
        self.refresh_voices(cx);
    }

    /// Re-asks the service for the voices it lists for the model now in the
    /// field, so the voice picker shows the voices that model actually serves
    /// rather than every voice on the server. A service that cannot be reached,
    /// or that lists none for the model, leaves the picker as it was instead of
    /// emptying it on a transient failure.
    fn refresh_voices(&mut self, cx: &mut Context<Self>) {
        let account = Account {
            provider: self.voice.provider,
            voice: self.voice.voice.read(cx).text().trim().to_owned(),
            key: SecretString::from(self.voice.key.read(cx).text().trim()).into(),
            address: Some(self.voice.address.read(cx).text().trim().to_owned()),
            model: Some(self.voice.model.read(cx).text().trim().to_owned()),
        };
        // Without a reachable address there is nothing to ask; keep the list.
        if account.base().is_none() {
            return;
        }
        // Disable the picker while this query runs, so no voice from the
        // previous model can be chosen while the new list is in flight.
        self.voice.refreshing_voices = true;
        self.voice.model_queries += 1;
        let query = self.voice.model_queries;
        let epoch = self.voice.account_epoch;
        let job = cx
            .background_executor()
            .spawn(async move { voice::discover::voices(&account) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                // The account changed under this query; its answer belongs
                // to the old one. If nothing newer is in flight for this
                // account, the picker is free again.
                if this.voice.account_epoch != epoch {
                    if this.voice.model_queries == query {
                        this.voice.refreshing_voices = false;
                    }
                    return;
                }
                // A newer edit superseded this query; only the newest answer
                // may land over the voice list.
                if this.voice.model_queries != query {
                    return;
                }
                this.voice.refreshing_voices = false;
                if let Ok(choices) = result {
                    this.voice.choices = choices;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn voice_picker(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::settings_window::inputs::DropdownField;
        let field = DropdownField::SpeechVoice;
        let selected = self
            .voice
            .choices
            .iter()
            .position(|c| c.voice_id == self.voice.voice.read(cx).text())
            .unwrap_or(0);
        let options: Vec<SharedString> = self
            .voice
            .choices
            .iter()
            .map(|choice| choice.name.clone().into())
            .collect();
        let view = cx.entity().downgrade();
        let (opener, picker) = (view.clone(), view.clone());
        ui::dropdown(
            &self.theme,
            field.selector(),
            fl!("settings-voice-choose"),
            false,
            !self.voice.busy && !options.is_empty(),
            self.dropdown.as_ref().filter(|d| d.field == field),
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

    /// The model field as an editable combobox: type a model id, or pick one of
    /// the speech models Discover found. TTS needs a model that can speak, so
    /// the list is scoped to `speech` models only.
    fn model_combobox(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::settings_window::inputs::DropdownField;
        let field = DropdownField::SpeechModel;
        let selected = self
            .voice
            .discovered_models
            .iter()
            .filter(|model| model.speech)
            .position(|model| model.id == self.voice.model.read(cx).text())
            .unwrap_or(0);
        let options: Vec<SharedString> = self
            .voice
            .discovered_models
            .iter()
            .filter(|model| model.speech)
            .map(|model| model.id.clone().into())
            .collect();
        let view = cx.entity().downgrade();
        let (opener, picker) = (view.clone(), view.clone());
        crate::dropdown::combobox(
            &self.theme,
            "voice-model-combo",
            self.voice.model.clone(),
            !self.voice.busy && !options.is_empty(),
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

    /// The voice field as an editable combobox: type a voice id, or pick one
    /// Discover or the provider found. Merges the old text input and the
    /// separate picker button for the Custom provider.
    fn voice_combobox(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::settings_window::inputs::DropdownField;
        let field = DropdownField::SpeechVoice;
        let selected = self
            .voice
            .choices
            .iter()
            .position(|c| c.voice_id == self.voice.voice.read(cx).text())
            .unwrap_or(0);
        let options: Vec<SharedString> = self
            .voice
            .choices
            .iter()
            .map(|choice| choice.name.clone().into())
            .collect();
        let view = cx.entity().downgrade();
        let (opener, picker) = (view.clone(), view.clone());
        crate::dropdown::combobox(
            &self.theme,
            "voice-combo",
            self.voice.voice.clone(),
            !self.voice.busy && !self.voice.refreshing_voices && !options.is_empty(),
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

    fn voice_editor(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let idle = !self.voice.busy;
        // Discover needs an address to ask; the button stays dim without one.
        let address_ready = idle && !self.voice.address.read(cx).text().trim().is_empty();
        let action = |id: &'static str, label: String, kind, cx: &mut Context<Self>| {
            if kind == ActionKind::Preview && self.voice.previewing {
                return ui::button(theme, id, fl!("settings-voice-stop"), true)
                    .on_click(|_, _, _| voice::Session::stop_preview());
            }
            let enabled = idle
                && (kind != ActionKind::Disconnect
                    || self
                        .voice
                        .saved
                        .as_ref()
                        .is_some_and(|a| a.provider == self.voice.provider))
                && (self.voice.verifier.is_none()
                    || matches!(kind, ActionKind::Authorize | ActionKind::Disconnect));
            ui::button(theme, id, label, enabled).when(enabled, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| this.voice_action(kind, cx)))
            })
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(self.voice.provider == Provider::OpenRouter, |page| {
                page.child(
                    ui::button(theme, "voice-sign-in", fl!("settings-voice-sign-in"), idle).when(
                        idle,
                        |button| {
                            button.on_click(cx.listener(|this, _, _, cx| {
                                match voice::sign_in() {
                                    Ok((verifier, url)) => {
                                        this.voice.verifier = Some(verifier);
                                        this.voice.key.update(cx, |field, cx| {
                                            field.clear(cx);
                                            field.set_placeholder(&fl!("settings-voice-code"), cx);
                                        });
                                        cx.open_url(&url);
                                    }
                                    Err(e) => this.voice.notice = e.to_string(),
                                }
                                cx.notify();
                            }))
                        },
                    ),
                )
            })
            .when(self.voice.provider.needs_address(), |page| {
                page.child(ui::section(
                    theme,
                    &fl!("settings-voice-section-server"),
                    None,
                ))
                .child(
                    ui::row(theme, "voice-address", fl!("settings-voice-address"))
                        .control(div().w(px(220.)).child(self.voice.address.clone())),
                )
                .child(
                    // A bare button stretches across the flex column; wrap it so
                    // it stays content-width like the prototype's .btn.
                    div().flex().child(
                        ui::button(
                            theme,
                            "voice-discover",
                            fl!("settings-voice-discover"),
                            address_ready,
                        )
                        .when(address_ready, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.discover_models(cx)))
                        }),
                    ),
                )
                .child(
                    ui::row(theme, "voice-model", fl!("settings-voice-model"))
                        .control(div().w(px(220.)).child(self.model_combobox(cx))),
                )
                .child(self.control_note(fl!("settings-voice-custom-note")))
            })
            .when(self.voice.provider.needs_address(), |page| {
                page.child(ui::section(
                    theme,
                    &fl!("settings-voice-section-access"),
                    None,
                ))
            })
            .child(
                ui::row(
                    theme,
                    "voice-key",
                    if self.voice.verifier.is_some() {
                        fl!("settings-voice-code")
                    } else if self.voice.provider.needs_address() {
                        fl!("settings-voice-api-key-optional")
                    } else {
                        fl!("settings-voice-api-key")
                    },
                )
                .control(div().w(px(220.)).child(self.voice.key.clone())),
            )
            .when(self.voice.provider == Provider::ElevenLabs, |page| {
                let id = voice::looks_like_elevenlabs_id(self.voice.key.read(cx).text());
                page.when(id, |page| {
                    page.child(
                        div()
                            .text_color(rgb(theme.palette[3]))
                            .child(fl!("settings-voice-elevenlabs-not-id")),
                    )
                })
                .child(self.control_note(fl!("settings-voice-elevenlabs-permissions")))
            })
            .when(self.voice.provider == Provider::Gemini, |page| {
                page.child(self.control_note(fl!("settings-voice-gemini-key")))
            })
            .when(self.voice.verifier.is_some(), |page| {
                page.child(action(
                    "voice-authorize",
                    fl!("settings-voice-authorize"),
                    ActionKind::Authorize,
                    cx,
                ))
            })
            .when(self.voice.provider.needs_address(), |page| {
                page.child(ui::section(
                    theme,
                    &fl!("settings-voice-section-voice"),
                    None,
                ))
                .child(
                    ui::row(theme, "voice-id", fl!("settings-voice-id"))
                        .control(div().w(px(240.)).child(self.voice_combobox(cx))),
                )
            })
            .when(!self.voice.provider.needs_address(), |page| {
                page.child(
                    ui::row(theme, "voice-id", fl!("settings-voice-id"))
                        .control(div().w(px(200.)).child(self.voice.voice.clone()))
                        .control(self.voice_picker(cx)),
                )
            })
            .when(self.voice.provider == Provider::ElevenLabs, |page| {
                page.child(
                    ui::button(theme, "voice-refresh", fl!("settings-voice-refresh"), idle).when(
                        idle,
                        |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.load_voices(cx)))
                        },
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(action(
                        "voice-preview",
                        fl!("settings-voice-preview"),
                        ActionKind::Preview,
                        cx,
                    ))
                    .child(action(
                        "voice-save",
                        fl!("settings-voice-save"),
                        ActionKind::Save,
                        cx,
                    ))
                    .child(action(
                        "voice-disconnect",
                        fl!("settings-voice-disconnect"),
                        ActionKind::Disconnect,
                        cx,
                    )),
            )
            .child(self.control_note(self.voice.notice.clone()))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ActionKind {
    Authorize,
    Preview,
    Save,
    Disconnect,
}

#[cfg(test)]
mod tests;
