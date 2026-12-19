//! The transcription editor's Test button: record a few seconds from the
//! microphone, send them to the edited provider, and show what came back,
//! so a wrong key or a model the service does not serve shows up here
//! rather than in voice mode.
use super::*;
use crate::voice::listen::Recorder;
use std::time::Duration;

/// The longest a test recording runs before it stops on its own.
const MAX_SECONDS: u32 = 30;
/// Shorter than this, a recording holds no word worth sending.
const MIN_SECONDS: f64 = 0.2;
/// How often a running recording is checked for having stopped on its own,
/// at its length cap or on a microphone failure.
const WATCH: Duration = Duration::from_millis(150);

/// Where the Test button's run is.
#[derive(Default)]
pub(in crate::settings_window) enum Probe {
    #[default]
    Idle,
    /// Recording what the user says for the account the run checked.
    Recording {
        recorder: Recorder,
        account: Box<TranscriptionAccount>,
    },
    /// The recording is on its way to the provider.
    Transcribing,
}

/// What a test run found: the provider's text, or `None` when the recording
/// held nothing worth sending.
type Outcome = Result<Option<String>, voice::Error>;

impl Transcription {
    /// Stops a running test and drops whatever result is still in flight.
    pub(in crate::settings_window) fn cancel_probe(&mut self) {
        if let Probe::Recording { recorder, .. } = std::mem::take(&mut self.probe) {
            // Signals the capture worker without joining it, so the UI
            // thread never waits on the microphone.
            recorder.cancel();
        }
        self.probe_run += 1;
    }
}

impl SettingsWindow {
    /// Starts recording for the edited account; the button turns to Stop in
    /// the same frame.
    pub(in crate::settings_window) fn start_probe(&mut self, cx: &mut Context<Self>) {
        let account = self.edited_transcription(cx);
        self.start_probe_with(account, cx);
    }

    /// Starts recording for the currently active transcription account directly
    /// from the Voice page.
    pub(in crate::settings_window) fn start_saved_probe(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.active_transcription() else {
            return;
        };
        self.start_probe_with(account, cx);
    }

    fn start_probe_with(&mut self, account: TranscriptionAccount, cx: &mut Context<Self>) {
        if self.voice.busy || !matches!(self.voice.transcription.probe, Probe::Idle) {
            return;
        }
        let state = &mut self.voice.transcription;
        if !account.valid() {
            state.notice = voice::Error::TranscriptionInvalid.to_string();
            cx.notify();
            return;
        }
        state.notice.clear();
        match Recorder::start(MAX_SECONDS) {
            Ok(recorder) => {
                state.probe_run += 1;
                state.probe = Probe::Recording {
                    recorder,
                    account: Box::new(account),
                };
                let run = state.probe_run;
                self.watch_probe(run, cx);
            }
            Err(error) => state.notice = voice::Error::Microphone(error.to_string()).to_string(),
        }
        cx.notify();
    }

    /// Ends the recording the user stopped, or that stopped on its own, and
    /// sends it to the provider.
    pub(in crate::settings_window) fn stop_probe(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.voice.transcription;
        let Probe::Recording { recorder, account } = std::mem::take(&mut state.probe) else {
            return;
        };
        self.finish_probe(
            move || {
                // Joins the capture worker, so this runs off the UI thread.
                let wav = recorder.finish()?;
                if wav.seconds() < MIN_SECONDS || !wav.has_audio() {
                    return Ok(None);
                }
                let language = transcribe::effective_language(&account);
                transcribe::transcribe(&account, &wav, language.as_deref()).map(Some)
            },
            cx,
        );
    }

    /// Shows Transcribing at once and runs `job` on the background executor,
    /// leaving its text or its exact error in the editor's notice.
    pub(in crate::settings_window) fn finish_probe(
        &mut self,
        job: impl FnOnce() -> Outcome + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.voice.transcription;
        state.probe = Probe::Transcribing;
        state.probe_run += 1;
        let run = state.probe_run;
        cx.notify();
        let job = cx.background_executor().spawn(async move { job() });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.voice.transcription;
                // Cancelled or superseded while in flight: the editor has
                // moved on, and this answer is for a run nobody waits on.
                if state.probe_run != run {
                    return;
                }
                state.probe = Probe::Idle;
                state.notice = match result {
                    Ok(Some(text)) if !text.trim().is_empty() => fl!(
                        "settings-voice-transcription-test-heard",
                        text = text.trim()
                    ),
                    Ok(_) => fl!("settings-voice-transcription-test-silent"),
                    Err(error) => error.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Stops the recording once it stopped on its own, so a full or failed
    /// capture does not wait for the user to click Stop.
    fn watch_probe(&mut self, run: usize, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH).await;
                let running = this.update(cx, |this, cx| {
                    let state = &this.voice.transcription;
                    let Probe::Recording { recorder, .. } = &state.probe else {
                        return false;
                    };
                    if state.probe_run != run {
                        return false;
                    }
                    if recorder.finished() {
                        this.stop_probe(cx);
                        return false;
                    }
                    true
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The Test button: Test, Stop while recording, Transcribing after.
    pub(super) fn probe_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let id = "voice-transcription-test";
        match self.voice.transcription.probe {
            Probe::Idle => {
                let enabled = !self.voice.busy;
                ui::button(theme, id, fl!("settings-voice-transcription-test"), enabled)
                    .when(enabled, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| this.start_probe(cx)))
                    })
            }
            Probe::Recording { .. } => ui::button(
                theme,
                id,
                fl!("settings-voice-transcription-test-stop"),
                true,
            )
            .on_click(cx.listener(|this, _, _, cx| this.stop_probe(cx))),
            Probe::Transcribing => ui::button(
                theme,
                id,
                fl!("settings-voice-transcription-test-busy"),
                false,
            ),
        }
    }

    /// The page-level quick Test mic button: Test mic, Stop while recording,
    /// Transcribing after.
    pub(super) fn quick_probe_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let id = "voice-quick-transcription-test";
        match self.voice.transcription.probe {
            Probe::Idle => {
                let enabled = !self.voice.busy;
                ui::button(
                    theme,
                    id,
                    fl!("settings-voice-transcription-test-mic"),
                    enabled,
                )
                .when(enabled, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.start_saved_probe(cx)))
                })
            }
            Probe::Recording { .. } => ui::button(
                theme,
                id,
                fl!("settings-voice-transcription-test-stop"),
                true,
            )
            .on_click(cx.listener(|this, _, _, cx| this.stop_probe(cx))),
            Probe::Transcribing => ui::button(
                theme,
                id,
                fl!("settings-voice-transcription-test-busy"),
                false,
            ),
        }
    }

    /// The line under the buttons while a test runs.
    pub(super) fn probe_status(&self) -> Option<String> {
        match self.voice.transcription.probe {
            Probe::Recording { .. } => Some(fl!("settings-voice-transcription-test-recording")),
            Probe::Idle | Probe::Transcribing => None,
        }
    }
}
