//! Discover what an OpenAI-compatible service offers: which of its models can
//! speak or write down speech, and which voices it lists. The settings page
//! uses it so the user picks a model and voice the server actually serves,
//! instead of guessing names that come back as errors.

use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

use super::{
    Account, Choice, ERROR_BODY_LIMIT, Error, error_detail, http_agent_lenient,
    transcribe::TranscriptionAccount,
};
use crate::i18n::fl;

/// The most of a listing read into memory. A model or voice list is small, but
/// the cap bounds a service that answers with far more than expected.
const LIST_LIMIT: u64 = 2 * 1024 * 1024;

/// Markers a model's name or metadata can carry when it synthesizes speech.
const SPEECH: [&str; 4] = ["tts", "text-to-speech", "speak", "kokoro"];
/// Markers a model's name or metadata can carry when it writes down speech.
const TRANSCRIBE: [&str; 5] = ["transcri", "whisper", "speech-to-text", "stt", "asr"];

/// One model the service lists, and what it can do.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct FoundModel {
    pub id: String,
    pub speech: bool,
    pub transcribe: bool,
}

/// What one discovery at one address found.
pub(crate) struct Discovery {
    pub models: Vec<FoundModel>,
    /// The voices the service lists; empty when it lists none.
    pub voices: Vec<Choice>,
}

impl Discovery {
    /// A short report of what was found, for the settings notice. The labels
    /// are the app's own; model and voice names are arguments, in the
    /// service's words, so the notice follows the app's language.
    pub(crate) fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let speech: Vec<&str> = self
            .models
            .iter()
            .filter(|model| model.speech)
            .map(|model| model.id.as_str())
            .collect();
        let written: Vec<&str> = self
            .models
            .iter()
            .filter(|model| model.transcribe)
            .map(|model| model.id.as_str())
            .collect();
        if self.models.is_empty() {
            parts.push(fl!("settings-voice-discover-no-models"));
        } else {
            if !speech.is_empty() {
                parts.push(fl!(
                    "settings-voice-discover-speech",
                    models = speech.join(", ")
                ));
            }
            if !written.is_empty() {
                parts.push(fl!(
                    "settings-voice-discover-transcription",
                    models = written.join(", ")
                ));
            }
            if speech.is_empty() && written.is_empty() {
                parts.push(fl!(
                    "settings-voice-discover-none-capable",
                    count = self.models.len()
                ));
            }
        }
        if self.voices.is_empty() {
            parts.push(fl!("settings-voice-discover-no-voices"));
        } else {
            let voices: Vec<&str> = self
                .voices
                .iter()
                .map(|voice| voice.voice_id.as_str())
                .collect();
            parts.push(fl!(
                "settings-voice-discover-voices",
                voices = voices.join(", ")
            ));
        }
        parts.join("  ·  ")
    }
}

#[derive(Deserialize)]
struct ModelsPage {
    #[serde(default)]
    data: Vec<Value>,
}

/// Asks the service at the account's address which models and voices it serves.
pub(crate) fn discover(account: &Account) -> Result<Discovery, Error> {
    let base = account.base().ok_or(Error::Invalid)?;
    let key = account.key.expose();
    let bytes = fetch_at(&base, key, "models", None)?;
    let page: ModelsPage = serde_json::from_slice(&bytes)?;
    let models = page.data.iter().filter_map(classify).collect();
    // Voices are a courtesy: many services have no such endpoint, and missing
    // one is not a failure to discover the models.
    let voices = fetch_at(&base, key, "audio/voices", None)
        .ok()
        .map(|bytes| parse_voices(&bytes))
        .unwrap_or_default();
    Ok(Discovery { models, voices })
}

/// Asks an OpenAI-compatible transcription service which models it serves.
pub(crate) fn discover_transcription(account: &TranscriptionAccount) -> Result<Discovery, Error> {
    let base = account.base().ok_or(Error::TranscriptionInvalid)?;
    let bytes = fetch_at(&base, account.key.expose(), "models", None)?;
    let page: ModelsPage = serde_json::from_slice(&bytes)?;
    let models = page.data.iter().filter_map(classify).collect();
    Ok(Discovery {
        models,
        voices: Vec::new(),
    })
}

/// The voices the service lists for one model, narrowing the listing to that
/// model. The settings page calls this when a model is chosen, so the voice
/// picker offers the voices that model actually serves rather than every voice
/// on the server.
pub(crate) fn voices(account: &Account) -> Result<Vec<Choice>, Error> {
    // Speech names `account.model()`, which defaults when the field is
    // empty, so the listing must be scoped to that same model rather than
    // to every voice on the server — a voice of another model can fail
    // during Preview or read-aloud.
    let base = account.base().ok_or(Error::Invalid)?;
    let bytes = fetch_at(
        &base,
        account.key.expose(),
        "audio/voices",
        Some(account.model()),
    )?;
    Ok(parse_voices(&bytes))
}

/// GETs `{base}/{segment}` with an optional bearer `key` and returns the answer
/// body. A non-empty `model` narrows the request to one model, such as the
/// voices a chosen model serves.
fn fetch_at(
    base: &url::Url,
    key: &str,
    segment: &str,
    model: Option<&str>,
) -> Result<Vec<u8>, Error> {
    let mut url = base.clone();
    url.set_path(&format!("{}/{segment}", url.path().trim_end_matches('/')));
    if let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) {
        url.query_pairs_mut().append_pair("model", model);
    }
    let mut request = http_agent_lenient(30).get(url.as_str());
    if !key.is_empty() {
        request = request.header("Authorization", format!("Bearer {key}"));
    }
    let mut response = request.call()?;
    let status = response.status();
    if !status.is_success() {
        let detail = response
            .body_mut()
            .with_config()
            .limit(ERROR_BODY_LIMIT)
            .read_to_vec()
            .map(|bytes| error_detail(&bytes))
            .unwrap_or_else(|_| "it gave no reason".to_owned());
        return Err(Error::Rejected {
            status: status.as_u16(),
            detail,
        });
    }
    response
        .body_mut()
        .with_config()
        .limit(LIST_LIMIT)
        .read_to_vec()
        .map_err(Error::Http)
}

/// Reads one listed model and decides what it can do, preferring what the
/// service says about it in its own metadata and falling back to its name.
fn classify(model: &Value) -> Option<FoundModel> {
    let id = model.get("id")?.as_str()?;
    let mut meta = String::new();
    for (key, value) in model.as_object()? {
        if key != "id" {
            meta.push(' ');
            meta.push_str(key);
            collect_strings(value, &mut meta);
        }
    }
    let meta = meta.to_lowercase();
    let name = id.to_lowercase();
    Some(FoundModel {
        id: id.to_owned(),
        speech: has(&meta, &SPEECH) || has(&name, &SPEECH),
        transcribe: has(&meta, &TRANSCRIBE) || has(&name, &TRANSCRIBE),
    })
}

/// Whether `text` holds any of the `markers`.
fn has(text: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| text.contains(marker))
}

/// Appends every string in `value`, keys included, so metadata in any shape can
/// be searched for a capability marker.
fn collect_strings(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => {
            out.push(' ');
            out.push_str(text);
        }
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(map) => {
            for (key, value) in map {
                out.push(' ');
                out.push_str(key);
                collect_strings(value, out);
            }
        }
        _ => {}
    }
}

/// Reads a voices listing, tolerating the shapes services use: bare names, or
/// objects with an id and a name, under `data` or `voices`.
fn parse_voices(bytes: &[u8]) -> Vec<Choice> {
    #[derive(Deserialize)]
    struct Page {
        #[serde(default)]
        data: Vec<Value>,
        #[serde(default)]
        voices: Vec<Value>,
    }
    let Ok(page) = serde_json::from_slice::<Page>(bytes) else {
        return Vec::new();
    };
    // A service may list the same voice under both `data` and `voices`, or
    // repeat one within a list, so key on the voice id and keep each once.
    let mut seen = HashSet::new();
    page.data
        .into_iter()
        .chain(page.voices)
        .filter_map(|entry| {
            let Some(name) = entry.as_str() else {
                let id = entry
                    .get("voice_id")
                    .or_else(|| entry.get("id"))?
                    .as_str()?;
                if id.is_empty() {
                    return None;
                }
                let name = entry.get("name").and_then(Value::as_str).unwrap_or(id);
                return Some(Choice {
                    voice_id: id.to_owned(),
                    name: name.to_owned(),
                });
            };
            Some(Choice {
                voice_id: name.to_owned(),
                name: name.to_owned(),
            })
        })
        .filter(|choice| seen.insert(choice.voice_id.clone()))
        .take(100)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
