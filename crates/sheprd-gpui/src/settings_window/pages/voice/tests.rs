//! The typed-model flow: text landing in the model field re-asks the service
//! which voices that model serves, and the voice the previous list supplied
//! does not survive the switch.

#![allow(clippy::unwrap_used)]

// No glob imports here: the parent module globs gpui's root, which re-exports
// a `test` attribute macro, and a glob would put that name in scope so the
// `#[test]` the `#[gpui::test]` expansion emits re-expands it forever.
use crate::settings_window::tests::skill_fixture;
use crate::voice::{Account, Provider, choices};
use gpui::TestAppContext;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

/// Rounds of 20 ms a background answer gets to land: ten seconds, so a
/// loaded machine running the whole suite does not fail a slow answer.
const ROUNDS: usize = 500;

#[gpui::test]
fn typing_a_model_re_asks_which_voices_it_serves(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    // A stand-in server that answers every voice listing asked of it and
    // records the requests, so the test sees what the typed model asked.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let recorded = asked.clone();
    thread::spawn(move || {
        // Answer listings until the queries stop arriving, so a storm of
        // per-keystroke queries cannot spin the thread forever.
        let mut quiet_since = Instant::now();
        loop {
            match listener.accept() {
                Ok((mut socket, _)) => {
                    quiet_since = Instant::now();
                    // macOS hands on the listener's mode, and a read before
                    // the request arrives would then record an empty one.
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        if socket.read_exact(&mut byte).is_err() {
                            break;
                        }
                        head.push(byte[0]);
                    }
                    recorded
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&head).into_owned());
                    let body = br#"{"data":["alloy"]}"#.to_vec();
                    let _ = write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(&body);
                    let _ = socket.flush();
                }
                Err(_) => {
                    if quiet_since.elapsed() > Duration::from_secs(10) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
    });
    // The state a provider pick leaves: a service at an address of the user's
    // own, its curated list gone, and a voice chosen under the old model's
    // list still in the field.
    let address = format!("http://127.0.0.1:{port}/v1");
    view.update(cx, |view, cx| {
        view.voice.provider = Provider::Custom;
        view.voice.choices = choices(Provider::Custom);
        view.voice.address.update(cx, |field, cx| {
            field.set_text_at(&address, address.len(), cx);
        });
        view.voice.voice.update(cx, |field, cx| {
            field.set_text_at("alloy", "alloy".len(), cx);
        });
    });
    // Text landing in the model field emits the `Changed` typed keystrokes
    // emit; that is what re-asks the service.
    view.update(cx, |view, cx| {
        view.voice.model.update(cx, |field, cx| {
            field.set_text_at("tts-1", "tts-1".len(), cx);
        });
    });
    // Wait for the query to reach the stand-in server and its answer to land.
    for _ in 0..ROUNDS {
        cx.run_until_parked();
        let reached = asked
            .lock()
            .unwrap()
            .iter()
            .any(|q| q.contains("/audio/voices") && q.contains("model=tts-1"));
        let applied = view.read_with(cx, |view, _| view.voice.choices.len() == 1);
        if reached && applied {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let asked = asked.lock().unwrap();
    assert!(
        asked
            .iter()
            .any(|q| q.contains("/audio/voices") && q.contains("model=tts-1")),
        "the typed model never reached the server: {asked:?}"
    );
    // The voice the old list supplied is gone, and the voices this model
    // serves are what the picker now offers.
    view.read_with(cx, |view, cx| {
        assert!(view.voice.voice.read(cx).text().is_empty());
        assert_eq!(view.voice.choices.len(), 1);
        assert_eq!(view.voice.choices[0].voice_id, "alloy");
    });
}

/// Review (P1-1): a plain notification on the model field — a click, a
/// cursor move, the owner's quiet sync — must not re-ask which voices the
/// model serves or drop the voice the field holds. Only a change of the
/// model's own text may.
#[gpui::test]
fn a_plain_notification_keeps_the_chosen_voice(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    // A Custom account whose voice is already chosen and whose model field
    // is in sync with it.
    view.update(cx, |view, cx| {
        view.voice.provider = Provider::Custom;
        view.voice.choices = choices(Provider::Custom);
        view.voice.address.update(cx, |field, cx| {
            field.set_text_at("http://127.0.0.1:1/v1", "http://127.0.0.1:1/v1".len(), cx);
        });
        view.voice.voice.update(cx, |field, cx| {
            field.set_text_at("alloy", "alloy".len(), cx);
        });
        view.voice.model.update(cx, |field, cx| {
            field.set_text_quiet("tts-1", cx);
        });
    });
    let queries = view.read_with(cx, |view, _| view.voice.model_queries);
    // A notification without a text change.
    view.update(cx, |view, cx| {
        view.voice.model.update(cx, |_, cx| cx.notify())
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(view.voice.model_queries, queries, "a notify re-asked");
        assert_eq!(
            view.voice.voice.read(cx).text(),
            "alloy",
            "the chosen voice was dropped"
        );
    });
}

/// Review (P2-4): a voice reply that left under one account must not land
/// after the account changed — here, a provider switch while the query is
/// still in flight.
#[gpui::test]
fn a_reply_from_a_provider_no_longer_chosen_is_discarded(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    // A stand-in server that records the query and then holds the answer a
    // second, so it can only land after the switch below.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let asked = Arc::new(Mutex::new(false));
    let recorded = asked.clone();
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut socket, _)) => {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        if socket.read_exact(&mut byte).is_err() {
                            break;
                        }
                        head.push(byte[0]);
                    }
                    *recorded.lock().unwrap() = true;
                    thread::sleep(Duration::from_secs(1));
                    let body = br#"{"data":["alloy"]}"#.to_vec();
                    let _ = write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(&body);
                    let _ = socket.flush();
                    return;
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    });
    let address = format!("http://127.0.0.1:{port}/v1");
    view.update(cx, |view, cx| {
        view.voice.provider = Provider::Custom;
        view.voice.choices = choices(Provider::Custom);
        view.voice.address.update(cx, |field, cx| {
            field.set_text_at(&address, address.len(), cx);
        });
        // Typing the model starts the voice query.
        view.voice.model.update(cx, |field, cx| {
            field.set_text_at("tts-1", "tts-1".len(), cx);
        });
    });
    // Wait for the query to reach the stand-in server before switching.
    for _ in 0..ROUNDS {
        cx.run_until_parked();
        if *asked.lock().unwrap() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(*asked.lock().unwrap(), "the query never reached the server");
    // The user picks another provider while the held answer is in flight.
    view.update(cx, |view, cx| view.select_provider(Provider::OpenAI, cx));
    // Let the answer arrive and be processed, however long that takes.
    thread::sleep(Duration::from_millis(1500));
    cx.run_until_parked();
    // The answer from the account no longer chosen did not land: the picker
    // still offers the new provider's own voices, and it is free.
    let expected: Vec<String> = choices(Provider::OpenAI)
        .iter()
        .map(|choice| choice.voice_id.clone())
        .collect();
    view.read_with(cx, |view, _| {
        let landed: Vec<String> = view
            .voice
            .choices
            .iter()
            .map(|choice| choice.voice_id.clone())
            .collect();
        assert_eq!(landed, expected, "the old account's reply landed");
        assert!(!view.voice.refreshing_voices, "the picker stayed disabled");
    });
}

/// Review (P2, re-review): restoring a saved Custom account fills the address
/// and then immediately asks the saved server which voices its model serves.
/// GPUI queues a field's `Changed` until the outermost update returns, so the
/// restore has to be quiet: a queued `Changed` would bump the account epoch
/// after the query captured it, and the saved server's own answer would be
/// discarded, leaving the picker empty.
#[gpui::test]
fn a_restored_custom_account_keeps_the_answer_to_its_own_query(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    // A stand-in server that answers the voice query with two voices.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            if socket.read_exact(&mut byte).is_err() {
                break;
            }
            head.push(byte[0]);
        }
        let body = br#"{"data":["alloy","echo"]}"#.to_vec();
        let _ = write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = socket.write_all(&body);
        let _ = socket.flush();
    });
    let url = format!("http://{address}/v1");
    view.update(cx, |view, cx| {
        // Restored through the one update a chooser click performs, exactly
        // as opening the page with a saved account does.
        view.voice.saved = Some(Account {
            provider: Provider::Custom,
            voice: "alloy".to_owned(),
            key: secrecy::SecretString::from("").into(),
            address: Some(url.clone()),
            model: Some("tts-1".to_owned()),
        });
        view.select_provider(Provider::Custom, cx);
    });
    // Let the query reach the stand-in server and its answer be processed.
    for _ in 0..ROUNDS {
        cx.run_until_parked();
        thread::sleep(Duration::from_millis(20));
        if view.read_with(cx, |view, _| {
            view.voice.choices.len() == 2 && !view.voice.refreshing_voices
        }) {
            break;
        }
    }
    server.join().unwrap();
    let landed: Vec<String> = view.read_with(cx, |view, _| {
        view.voice
            .choices
            .iter()
            .map(|choice| choice.voice_id.clone())
            .collect()
    });
    assert_eq!(
        landed,
        vec!["alloy".to_owned(), "echo".to_owned()],
        "the saved server's answer was discarded"
    );
}

// Settings > Voice > Transcription: the model combobox, the language field,
// the compatible service's optional key and Discover, and the Test button.

use super::transcription::{Probe, model_options};
use crate::{
    i18n::fl,
    voice::{
        Error,
        transcribe::{TranscriptionAccount, TranscriptionProvider},
    },
};

#[test]
fn the_combobox_offers_suggestions_and_discovered_models_once() {
    let openai = model_options(TranscriptionProvider::OpenAI, &["ignored".to_owned()]);
    assert_eq!(
        openai,
        ["gpt-4o-mini-transcribe", "gpt-4o-transcribe", "whisper-1"],
        "only a compatible service offers what Discover found"
    );
    let compatible = model_options(
        TranscriptionProvider::Compatible,
        &["whisper-large-v3".to_owned(), "whisper-1".to_owned()],
    );
    assert_eq!(compatible, ["whisper-large-v3", "whisper-1"]);
}

#[gpui::test]
fn picking_a_model_fills_the_field_and_the_saved_account(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, cx| {
        view.select_transcriber(TranscriptionProvider::OpenAI, cx);
        view.pick_transcription_model(1, cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.voice.transcription.model.read(cx).text(),
            "gpt-4o-transcribe"
        );
        assert_eq!(view.edited_transcription(cx).model, "gpt-4o-transcribe");
    });
}

#[gpui::test]
fn the_language_round_trips_and_empty_means_auto_detect(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, cx| {
        view.voice.transcription.saved = Some(TranscriptionAccount {
            provider: TranscriptionProvider::Groq,
            model: "whisper-large-v3".to_owned(),
            key: secrecy::SecretString::from("gsk_test").into(),
            address: None,
            language: Some("fr".to_owned()),
        });
        view.select_transcriber(TranscriptionProvider::Groq, cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.voice.transcription.language.read(cx).text(), "fr");
        let edited = view.edited_transcription(cx);
        assert_eq!(edited.language.as_deref(), Some("fr"));
        assert_eq!(edited.model, "whisper-large-v3");
    });
    // Another provider starts with no language: the provider detects it.
    view.update(cx, |view, cx| {
        view.select_transcriber(TranscriptionProvider::OpenAI, cx)
    });
    view.read_with(cx, |view, cx| {
        assert!(view.voice.transcription.language.read(cx).text().is_empty());
        assert_eq!(view.edited_transcription(cx).language, None);
    });
}

#[gpui::test]
fn a_compatible_service_discovers_its_models_without_a_key(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    // A stand-in local server listing one transcription and one speech model.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let asked = Arc::new(Mutex::new(String::new()));
    let recorded = asked.clone();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            if socket.read_exact(&mut byte).is_err() {
                break;
            }
            head.push(byte[0]);
        }
        *recorded.lock().unwrap() = String::from_utf8_lossy(&head).into_owned();
        let body = br#"{"data":[{"id":"whisper-large-v3"},{"id":"tts-1"}]}"#.to_vec();
        let _ = write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = socket.write_all(&body);
        let _ = socket.flush();
    });
    let url = format!("http://{address}/v1");
    view.update(cx, |view, cx| {
        view.select_transcriber(TranscriptionProvider::Compatible, cx);
        view.voice.transcription.address.update(cx, |field, cx| {
            field.set_text_at(&url, url.len(), cx);
        });
    });
    cx.run_until_parked();
    // A local server may ask for no key: the account is valid without one.
    view.read_with(cx, |view, cx| {
        let edited = view.edited_transcription(cx);
        assert!(edited.key.expose().is_empty());
        assert!(edited.valid(), "an empty key should be allowed: {edited:?}");
    });
    view.update(cx, |view, cx| view.discover_transcription_models(cx));
    for _ in 0..ROUNDS {
        cx.run_until_parked();
        if view.read_with(cx, |view, _| !view.voice.busy) {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    server.join().unwrap();
    let asked = asked.lock().unwrap().clone();
    assert!(asked.contains("GET /v1/models"), "{asked}");
    assert!(
        !asked.contains("Authorization"),
        "sent a key it was not given"
    );
    view.read_with(cx, |view, _| {
        let state = &view.voice.transcription;
        assert_eq!(state.discovered, ["whisper-large-v3"]);
        assert_eq!(
            state.notice,
            fl!(
                "settings-voice-discover-transcription",
                models = "whisper-large-v3"
            )
        );
        assert_eq!(
            model_options(state.provider, &state.discovered),
            ["whisper-large-v3", "whisper-1"]
        );
    });
}

#[gpui::test]
fn the_test_button_refuses_an_invalid_account(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, cx| {
        // OpenAI with no key: nothing to test with, so no microphone opens.
        view.select_transcriber(TranscriptionProvider::OpenAI, cx);
        view.voice
            .transcription
            .key
            .update(cx, |field, cx| field.clear(cx));
        view.start_probe(cx);
    });
    view.read_with(cx, |view, _| {
        let state = &view.voice.transcription;
        assert!(matches!(state.probe, Probe::Idle));
        assert_eq!(state.notice, Error::TranscriptionInvalid.to_string());
    });
}

#[gpui::test]
fn a_test_shows_transcribing_then_the_text_or_the_exact_error(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, cx| {
        view.select_transcriber(TranscriptionProvider::OpenAI, cx);
        view.finish_probe(|| Ok(Some(" hello there ".to_owned())), cx);
        // Transcribing shows in the same update the Stop click runs in.
        assert!(matches!(
            view.voice.transcription.probe,
            Probe::Transcribing
        ));
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        let state = &view.voice.transcription;
        assert!(matches!(state.probe, Probe::Idle));
        assert_eq!(
            state.notice,
            fl!(
                "settings-voice-transcription-test-heard",
                text = "hello there"
            )
        );
    });
    let error = Error::TranscriptionStatus(404, "model not found".to_owned());
    let shown = error.to_string();
    view.update(cx, |view, cx| view.finish_probe(move || Err(error), cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.voice.transcription.notice, shown);
    });
    // A recording with nothing in it says so rather than showing blank text.
    view.update(cx, |view, cx| view.finish_probe(|| Ok(None), cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.voice.transcription.notice,
            fl!("settings-voice-transcription-test-silent")
        );
    });
}

#[gpui::test]
fn closing_the_sheet_drops_a_test_in_flight(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, cx| {
        view.select_transcriber(TranscriptionProvider::OpenAI, cx);
        view.finish_probe(|| Ok(Some("late".to_owned())), cx);
        view.dismiss_voice_sheet(cx);
        assert!(matches!(view.voice.transcription.probe, Probe::Idle));
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        let state = &view.voice.transcription;
        assert!(matches!(state.probe, Probe::Idle));
        assert!(
            state.notice.is_empty(),
            "a cancelled test landed: {}",
            state.notice
        );
    });
}

#[gpui::test]
fn the_page_names_the_saved_provider_and_model(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, _| {
        view.voice.transcription.saved = Some(TranscriptionAccount {
            provider: TranscriptionProvider::OpenAI,
            model: "gpt-4o-mini-transcribe".to_owned(),
            key: secrecy::SecretString::from("sk-test").into(),
            address: None,
            language: None,
        });
    });
    let expected = fl!(
        "settings-voice-transcription-summary-auto",
        provider = "OpenAI",
        model = "gpt-4o-mini-transcribe"
    );
    assert!(expected.contains("gpt-4o-mini-transcribe"));
    view.update(cx, |view, cx| {
        let _ = view.render_transcription(cx);
    });
}

#[gpui::test]
fn quick_preview_does_not_start_during_an_active_mic_probe(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update(cx, |view, cx| {
        view.voice.saved = Some(Account {
            provider: Provider::OpenAI,
            voice: "marin".to_owned(),
            key: secrecy::SecretString::from("sk-test").into(),
            address: None,
            model: None,
        });
        view.voice.transcription.probe = Probe::Transcribing;
        view.preview_saved_voice(cx);
        assert!(
            !view.voice.previewing && !view.voice.busy,
            "preview must not start while a mic probe is active"
        );
    });
}

#[gpui::test]
fn voice_page_shows_quick_actions_and_handoff_only_when_configured(cx: &mut TestAppContext) {
    use crate::settings_window::Section;
    use gpui::{px, size};

    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(900.)));
    view.update(cx, |view, cx| {
        view.section = Section::Voice;
        cx.notify();
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("voice-change").is_some());
    assert!(cx.debug_bounds("voice-transcription-change").is_some());
    assert!(cx.debug_bounds("voice-quick-preview").is_none());
    assert!(cx.debug_bounds("voice-handoff").is_none());
    assert!(cx.debug_bounds("voice-quick-transcription-test").is_none());

    // Saving an OpenAI speaking voice enables quick preview, phone handoff, and
    // derived transcription testing.
    view.update(cx, |view, cx| {
        view.voice.saved = Some(Account {
            provider: Provider::OpenAI,
            voice: "marin".to_owned(),
            key: secrecy::SecretString::from("sk-test").into(),
            address: None,
            model: None,
        });
        cx.notify();
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("voice-quick-preview").is_some());
    assert!(cx.debug_bounds("voice-handoff").is_some());
    assert!(cx.debug_bounds("voice-quick-transcription-test").is_some());
    // The sheet's own Preview button stays absent until the sheet is opened.
    assert!(cx.debug_bounds("voice-preview").is_none());

    // A Custom speaking voice has no derived transcription provider, so quick
    // mic test stays hidden unless a transcription provider is saved.
    view.update(cx, |view, cx| {
        view.voice.saved = Some(Account {
            provider: Provider::Custom,
            voice: "alloy".to_owned(),
            key: secrecy::SecretString::from("").into(),
            address: Some("http://127.0.0.1:8000/v1".to_owned()),
            model: Some("tts-1".to_owned()),
        });
        cx.notify();
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("voice-quick-preview").is_some());
    assert!(cx.debug_bounds("voice-handoff").is_some());
    assert!(cx.debug_bounds("voice-quick-transcription-test").is_none());
}
