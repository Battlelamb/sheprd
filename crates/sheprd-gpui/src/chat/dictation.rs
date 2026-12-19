//! Inline dictation only edits the draft. Each recording owns its replies,
//! so dropping a pane or cancelling can never deliver words to a later take.

use super::{ChatInput, chats::ChatPane, view::Hues};
use crate::{
    SheprdWindow,
    i18n::fl,
    voice::{
        Error,
        listen::Recorder,
        transcribe::{self, TranscriptionAccount, Wav},
    },
};
use gpui::{prelude::*, *};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Instant,
};

#[derive(Default)]
struct Microphone(Option<WeakEntity<SheprdWindow>>);
impl Global for Microphone {}

#[derive(Default)]
pub(super) struct Dictation(State);

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Recording(Box<Recording>),
    Transcribing(Job<String>),
    Notice {
        message: String,
        settings: bool,
    },
}

struct Recording {
    // Absent in headless tests, which never open the user's microphone.
    recorder: Option<Recorder>,
    provider: Provider,
    started: Instant,
    seconds: u64,
    level: u8,
    stopped: bool,
}

enum Provider {
    Checking(Job<Option<TranscriptionAccount>>),
    Ready(TranscriptionAccount),
}

/// One bounded reply per blocking operation. Tests feed the very same
/// receiver without reading credentials or contacting a provider.
struct Job<T> {
    result: Receiver<Result<T, Error>>,
    #[cfg(test)]
    send: mpsc::SyncSender<Result<T, Error>>,
}

impl<T: Send + 'static> Job<T> {
    fn start(cx: &App, work: impl FnOnce() -> Result<T, Error> + Send + 'static) -> Self {
        let (send, result) = mpsc::sync_channel(1);
        if !cfg!(test) {
            let reply = send.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = reply.send(work());
                })
                .detach();
        }
        Self {
            result,
            #[cfg(test)]
            send,
        }
    }

    fn poll(&self) -> Option<Result<T, Error>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(Error::Stopped)),
        }
    }
}

pub(super) fn audible(wav: &Wav) -> bool {
    wav.seconds() >= 0.2 && wav.has_audio()
}

fn transcribe(recorder: Recorder, account: TranscriptionAccount) -> Result<String, Error> {
    let wav = recorder.finish()?;
    if !audible(&wav) {
        return Ok(String::new());
    }
    let language = transcribe::effective_language(&account);
    // No terminology hint is configured. Keep draft and chat text local.
    transcribe::transcribe_with_prompt(&account, &wav, language.as_deref(), None)
}

impl State {
    fn error(error: Error) -> Self {
        Self::Notice {
            settings: matches!(
                error,
                Error::TranscriptionInvalid
                    | Error::TranscriptionStatus(..)
                    | Error::Rejected { .. }
                    | Error::Account(_)
                    | Error::Store(_)
            ),
            message: error.to_string(),
        }
    }

    fn start(cx: &App) -> Self {
        let recorder = if cfg!(test) {
            None
        } else {
            match Recorder::start(120) {
                Ok(recorder) => Some(recorder),
                Err(error) => {
                    return Self::Notice {
                        message: error.to_string(),
                        settings: false,
                    };
                }
            }
        };
        Self::Recording(Box::new(Recording {
            recorder,
            provider: Provider::Checking(Job::start(cx, transcribe::account)),
            started: Instant::now(),
            seconds: 0,
            level: 0,
            stopped: false,
        }))
    }
}

impl Dictation {
    fn recording(&self) -> bool {
        matches!(&self.0, State::Recording(take) if !take.stopped)
    }

    fn busy(&self) -> bool {
        matches!(self.0, State::Transcribing(_))
            || matches!(&self.0, State::Recording(take) if take.stopped)
    }

    pub(super) fn label(&self) -> String {
        if self.recording() {
            fl!("chat-voice-dictation-stop")
        } else if self.busy() {
            fl!("chat-voice-dictation-transcribing")
        } else {
            fl!("chat-voice-dictation-start")
        }
    }

    fn cancel(&mut self) -> bool {
        if !self.recording() {
            return false;
        }
        // Recorder::drop signals the worker without joining it.
        self.0 = State::Idle;
        true
    }

    fn stop(&mut self, cx: &App) {
        let State::Recording(take) = &mut self.0 else {
            return;
        };
        // Stop sampling now even if the key store or executor is busy.
        if let Some(recorder) = &take.recorder {
            recorder.cancel();
        }
        take.stopped = true;
        let Provider::Ready(account) = &take.provider else {
            return;
        };
        let account = account.clone();
        let recorder = take.recorder.take();
        self.0 = State::Transcribing(Job::start(cx, move || {
            transcribe(recorder.ok_or(Error::Stopped)?, account)
        }));
    }

    fn poll_recording(&mut self, cx: &App) -> bool {
        let State::Recording(take) = &mut self.0 else {
            return false;
        };
        if let Provider::Checking(job) = &take.provider
            && let Some(found) = job.poll()
        {
            match found {
                Ok(Some(account)) => take.provider = Provider::Ready(account),
                Ok(None) => {
                    self.0 = State::Notice {
                        message: fl!("chat-voice-no-provider"),
                        settings: true,
                    };
                    return true;
                }
                Err(error) => {
                    self.0 = State::error(error);
                    return true;
                }
            }
        }
        if let Some(problem) = take.recorder.as_ref().and_then(Recorder::problem) {
            self.0 = State::Notice {
                message: problem,
                settings: false,
            };
            return true;
        }
        if take.stopped || take.recorder.as_ref().is_some_and(Recorder::finished) {
            if take.stopped && matches!(take.provider, Provider::Checking(_)) {
                return false;
            }
            self.stop(cx);
            return true;
        }
        let seconds = take.started.elapsed().as_secs();
        let level = take
            .recorder
            .as_ref()
            .map_or(0, |r| (r.level() * 24.) as u8);
        let changed = (take.seconds, take.level) != (seconds, level);
        (take.seconds, take.level) = (seconds, level);
        changed
    }
}

impl SheprdWindow {
    fn cancel_recordings(&mut self, cx: &mut Context<Self>) {
        if self
            .chats
            .all_panes_mut()
            .any(|pane| pane.dictation.cancel())
        {
            self.redraw_terminal(cx);
            cx.notify();
        }
    }

    pub(super) fn cancel_chat_dictation(&mut self, pane_id: &str, cx: &mut Context<Self>) -> bool {
        let cancelled = self
            .chats
            .pane_mut(pane_id)
            .is_some_and(|pane| pane.dictation.cancel());
        if cancelled {
            self.redraw_terminal(cx);
            cx.notify();
        }
        cancelled
    }

    fn toggle_chat_dictation(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        if pane.input() != ChatInput::Composer
            || !pane.session.transcript().status.accepts_prompts()
            || pane.dictation.busy()
        {
            return;
        }
        let stop = pane.dictation.recording();
        if !stop {
            let owner = cx.entity().downgrade();
            if let Some(previous) = cx.default_global::<Microphone>().0.replace(owner.clone())
                && previous != owner
            {
                let _ = previous.update(cx, Self::cancel_recordings);
            }
            self.cancel_recordings(cx);
            let voice = self
                .chats
                .panes()
                .find(|p| {
                    p.voice
                        .as_ref()
                        .is_some_and(|talk| talk.open_focus().is_some())
                })
                .map(|p| p.target.pane_id.clone());
            if let Some(id) = voice {
                self.close_chat_voice(&id, window, cx);
            }
        }
        // Focus on the explicit click. A delayed reply must never pull
        // the keyboard back from another pane the user has since selected.
        self.focus_chat(pane_id, window, cx);
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.long_form.preview = false;
            if stop {
                pane.dictation.stop(cx);
            } else {
                pane.dictation.0 = State::start(cx);
            }
        }
        self.redraw_terminal(cx);
        cx.notify();
    }

    pub(super) fn poll_chat_dictation(
        &mut self,
        shown: impl Fn(&str) -> bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = false;
        // There is at most one live recording. Include background hosts:
        // switching routes can leave another pane with the same local id.
        let cancel = self
            .chats
            .all_panes()
            .find(|pane| pane.dictation.recording())
            .is_some_and(|pane| {
                let id = &pane.target.pane_id;
                !self.chats.is_foreground_target(&pane.target)
                    || !shown(id)
                    || !self.chats.shown(id)
                    || pane.input() != ChatInput::Composer
                    || !pane.session.transcript().status.accepts_prompts()
                    || self.chats.panes().any(|other| {
                        other
                            .voice
                            .as_ref()
                            .is_some_and(|talk| talk.open_focus().is_some())
                    })
            });
        for pane in self.chats.all_panes_mut() {
            if cancel && pane.dictation.cancel() {
                changed = true;
                continue;
            }
            changed |= pane.dictation.poll_recording(cx);
            let State::Transcribing(job) = &pane.dictation.0 else {
                continue;
            };
            let Some(input) = pane.composer.as_ref() else {
                continue;
            };
            if input.read(cx).is_composing() {
                continue;
            }
            let Some(result) = job.poll() else { continue };
            pane.dictation.0 = match result {
                Err(error) => State::error(error),
                Ok(words) if words.trim().is_empty() => State::Notice {
                    message: fl!("chat-voice-dictation-silent"),
                    settings: false,
                },
                Ok(words) => {
                    input.update(cx, |input, cx| {
                        let mut draft = input.text().to_owned();
                        if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
                            draft.push(' ');
                        }
                        draft.push_str(words.trim());
                        input.rewrite(&draft, draft.len()..draft.len(), cx);
                    });
                    State::Idle
                }
            };
            changed = true;
        }
        changed
    }

    pub(super) fn render_chat_dictation_button(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pane_id = chat.target.pane_id.clone();
        let recording = chat.dictation.recording();
        let busy = chat.dictation.busy();
        let red = Hues::of(&self.theme).red;
        let (path, ink) = if recording {
            ("icons/stop.svg", red)
        } else {
            ("icons/mic.svg", self.theme.subtext())
        };
        self.chat_composer_action("chat-dictation", path, ink)
            .aria_label(chat.dictation.label())
            .when(recording, |button| {
                button
                    .border_1()
                    .border_color(rgb(red))
                    .bg(rgb(red).opacity(0.1))
            })
            .when(busy, |button| button.cursor_default().opacity(0.5))
            .when(!busy, |button| {
                button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.toggle_chat_dictation(&pane_id, window, cx);
                }))
            })
    }

    pub(super) fn render_chat_dictation_status(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let theme = &self.theme;
        let red = Hues::of(theme).red;
        let row = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .text_size(self.chat_small_text())
            .text_color(rgb(theme.subtext()));
        let pane_id = chat.target.pane_id.clone();
        match &chat.dictation.0 {
            State::Idle => None,
            State::Recording(take) if !take.stopped => Some(
                row.debug_selector(|| "chat-dictation-recording".into())
                    .child(
                        div()
                            .flex_none()
                            .w(px(28.))
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(theme.active))
                            .child(
                                div()
                                    .w(px(4. + f32::from(take.level)))
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(red)),
                            ),
                    )
                    .child(
                        div()
                            .id("chat-dictation-stop")
                            .cursor_pointer()
                            .child(fl!(
                                "chat-voice-dictation-recording",
                                seconds = take.seconds
                            ))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.toggle_chat_dictation(&pane_id, window, cx);
                            })),
                    ),
            ),
            State::Recording(_) | State::Transcribing(_) => Some(
                row.debug_selector(|| "chat-dictation-transcribing".into())
                    .child(fl!("chat-voice-dictation-transcribing")),
            ),
            State::Notice { message, settings } => Some(
                row.debug_selector(|| "chat-dictation-notice".into())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .id("chat-dictation-message")
                            .max_h(px(96.))
                            .overflow_y_scroll()
                            .text_color(rgb(red))
                            .child(message.clone()),
                    )
                    .when(*settings, |row| {
                        row.child(
                            div()
                                .id("chat-dictation-settings")
                                .debug_selector(|| "chat-dictation-settings".into())
                                .cursor_pointer()
                                .text_color(rgb(theme.primary()))
                                .child(fl!("chat-voice-open-settings"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    crate::settings_window::open_voice(cx.entity().downgrade(), cx);
                                })),
                        )
                    })
                    .child(
                        self.chat_composer_action(
                            "chat-dictation-dismiss",
                            "icons/close.svg",
                            theme.subtext(),
                        )
                        .aria_label(fl!("chat-voice-dictation-dismiss"))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(pane) = this.chats.pane_mut(&pane_id)
                                    && matches!(pane.dictation.0, State::Notice { .. })
                                {
                                    pane.dictation.0 = State::Idle;
                                    this.redraw_terminal(cx);
                                    cx.notify();
                                }
                            },
                        )),
                    ),
            ),
        }
    }
}

#[cfg(test)]
impl Dictation {
    pub(super) fn provider(&self, account: Option<TranscriptionAccount>) {
        let State::Recording(take) = &self.0 else {
            panic!("expected recording")
        };
        let Provider::Checking(job) = &take.provider else {
            panic!("expected provider lookup")
        };
        assert!(job.send.try_send(Ok(account)).is_ok());
    }

    pub(super) fn answer(&self, result: Result<String, Error>) {
        let State::Transcribing(job) = &self.0 else {
            panic!("expected transcription")
        };
        assert!(job.send.try_send(result).is_ok());
    }

    pub(super) fn notice(&self) -> Option<&str> {
        match &self.0 {
            State::Notice { message, .. } => Some(message),
            _ => None,
        }
    }
}
