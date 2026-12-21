//! Headless clicks drive the real composer. Only the microphone, credential
//! lookup and provider replies are simulated.
use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::{
    SheprdWindow,
    chat::dictation::{Dictation, audible},
    voice::{
        Error as VoiceError,
        transcribe::{TranscriptionAccount, TranscriptionProvider, Wav},
    },
};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use sheprd_client::ConnectTarget;

#[test]
fn short_or_silent_recordings_are_not_uploaded() {
    assert!(!audible(&Wav::new(16000, vec![500; 3199])));
    assert!(!audible(&Wav::new(16000, vec![0; 3200])));
    assert!(audible(&Wav::new(16000, vec![500; 3200])));
}

fn account() -> TranscriptionAccount {
    TranscriptionAccount {
        provider: TranscriptionProvider::OpenAI,
        model: "whisper-1".into(),
        key: secrecy::SecretString::from("fixture").into(),
        address: None,
        language: None,
    }
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

fn draft(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |view, cx| {
        view.chats
            .panes()
            .next()
            .unwrap()
            .composer
            .as_ref()
            .unwrap()
            .read(cx)
            .text()
            .to_owned()
    })
}

fn take<T>(
    view: &Entity<SheprdWindow>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&Dictation) -> T,
) -> T {
    view.read_with(cx, |view, _| {
        f(&view.chats.panes().next().unwrap().dictation)
    })
}

fn attach(view: &Entity<SheprdWindow>, program: &Program, cx: &mut VisualTestContext) -> Peer {
    let peer = attach_with(
        view,
        program,
        snapshot(cursor(1, 0), vec![agent(1, "Ready.")]),
        cx,
    );
    poll(view, program, cx);
    peer
}

fn record(view: &Entity<SheprdWindow>, program: &Program, cx: &mut VisualTestContext) {
    click("chat-dictation", cx);
    take(view, cx, |take| take.provider(Some(account())));
    poll(view, program, cx);
    assert!(cx.debug_bounds("chat-dictation-recording").is_some());
    click("chat-dictation", cx);
    poll(view, program, cx);
    assert!(cx.debug_bounds("chat-dictation-transcribing").is_some());
}

#[gpui::test]
fn microphone_beside_voice_appends_to_the_live_editable_draft(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach(&view, &program, cx);
    let mic = cx.debug_bounds("chat-dictation").unwrap();
    let voice = cx.debug_bounds("chat-voice").unwrap();
    assert!(mic.origin.x < voice.origin.x);
    assert!((mic.center().y - voice.center().y).abs() < gpui::px(2.));
    for (typed, words, expected) in [
        ("", "  Hello ", "Hello"),
        ("!", "world", "Hello! world"),
        (" ", "안녕", "Hello! world 안녕"),
    ] {
        record(&view, &program, cx);
        click("chat-dictation", cx);
        cx.simulate_input(typed);
        take(&view, cx, |take| take.answer(Ok(words.into())));
        poll(&view, &program, cx);
        assert_eq!(draft(&view, cx), expected);
        assert!(cx.debug_bounds("chat-dictation-transcribing").is_none());
    }
    cx.simulate_input("!");
    assert_eq!(draft(&view, cx), "Hello! world 안녕!");
}

#[gpui::test]
fn escape_in_long_form_cancels_only_the_recording(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach(&view, &program, cx);
    cx.simulate_input("Keep this");
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    click("chat-dictation", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-dictation-recording").is_some());
    cx.simulate_keystrokes("escape");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-dictation-recording").is_none());
    assert!(cx.debug_bounds("chat-dictation-transcribing").is_none());
    assert!(cx.debug_bounds("chat-long-form-write").is_some());
    assert_eq!(draft(&view, cx), "Keep this");
}

#[gpui::test]
fn stopping_before_lookup_finishes_and_rejection_preserve_the_draft(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach(&view, &program, cx);
    cx.simulate_input("Draft");
    click("chat-dictation", cx);
    poll(&view, &program, cx);
    click("chat-dictation", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-dictation-transcribing").is_some());
    take(&view, cx, |take| take.provider(Some(account())));
    poll(&view, &program, cx);
    let error = VoiceError::TranscriptionStatus(401, "Key refused".into());
    let message = error.to_string();
    take(&view, cx, |take| take.answer(Err(error)));
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-dictation-settings").is_some());
    take(&view, cx, |take| {
        assert_eq!(take.notice(), Some(message.as_str()))
    });
    click("chat-dictation-dismiss", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-dictation-notice").is_none());
    assert_eq!(draft(&view, cx), "Draft");
}

#[gpui::test]
fn missing_provider_offers_voice_settings(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach(&view, &program, cx);
    click("chat-dictation", cx);
    take(&view, cx, |take| take.provider(None));
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-dictation-recording").is_none());
    assert!(cx.debug_bounds("chat-dictation-notice").is_some());
    let before = cx.windows().len();
    click("chat-dictation-settings", cx);
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), before + 1);
}

#[gpui::test]
fn hiding_a_chat_cancels_capture(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach(&view, &program, cx);
    click("chat-dictation", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-dictation-recording").is_some());
    for raw in [true, false] {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.set_chat_raw("w1:p1", raw, window, cx));
        });
        poll(&view, &program, cx);
    }
    assert!(cx.debug_bounds("chat-dictation").is_some());
    assert!(cx.debug_bounds("chat-dictation-recording").is_none());
    assert!(cx.debug_bounds("chat-dictation-transcribing").is_none());
}

#[gpui::test]
fn another_window_takes_over_the_microphone(cx: &mut TestAppContext) {
    let (first, _first_peer, first_cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach(&first, &program, first_cx);
    click("chat-dictation", first_cx);
    poll(&first, &program, first_cx);
    assert!(first_cx.debug_bounds("chat-dictation-recording").is_some());

    let (second, _second_peer, second_cx) = open(cx, ConnectTarget::Local);
    let other = Program::new();
    let _other_stream = attach(&second, &other, second_cx);
    click("chat-dictation", second_cx);
    poll(&second, &other, second_cx);
    assert!(second_cx.debug_bounds("chat-dictation-recording").is_some());
    take(&first, second_cx, |take| {
        assert_eq!(take.label(), crate::i18n::fl!("chat-voice-dictation-start"))
    });
}
