//! Voice pairing over the private desktop control socket.
use super::{changes::AskId, github::Token};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    ElevenLabs,
    OpenAI,
    Deepgram,
    OpenRouter,
    /// Google's Gemini API, with a key from Google AI Studio.
    Gemini,
    /// Any service with OpenAI's speech API at its own address, such as a
    /// model server running on the user's machine.
    Custom,
}

impl Provider {
    pub const ALL: [Self; 6] = [
        Self::ElevenLabs,
        Self::OpenAI,
        Self::Gemini,
        Self::Deepgram,
        Self::OpenRouter,
        Self::Custom,
    ];

    /// The model an account naming none asks for. Only a custom service
    /// needs one, and every OpenAI-compatible server accepts this name.
    pub const CUSTOM_MODEL: &'static str = "tts-1";

    pub fn name(self) -> &'static str {
        match self {
            Self::ElevenLabs => "ElevenLabs",
            Self::OpenAI => "OpenAI",
            Self::Deepgram => "Deepgram",
            Self::OpenRouter => "OpenRouter",
            Self::Gemini => "Gemini",
            Self::Custom => "Custom",
        }
    }

    pub fn default_voice(self) -> &'static str {
        match self {
            Self::ElevenLabs => "JBFqnCBsd6RMkjVDRZzb",
            Self::OpenAI => "marin",
            Self::Deepgram => "aura-2-thalia-en",
            Self::OpenRouter => "en_paul_neutral",
            Self::Gemini => "Kore",
            Self::Custom => "alloy",
        }
    }

    /// Whether the account names the service's address.
    pub fn needs_address(self) -> bool {
        self == Self::Custom
    }

    /// Whether a paired phone can speak with this provider. Phones carry
    /// their own list of them and their own apps, so a service at an
    /// address the user typed stays on this computer.
    pub fn pairable(self) -> bool {
        self != Self::Custom
    }
}

/// The base of an API at `address`: HTTPS anywhere, plain HTTP only for a
/// host on this machine or its own network, where a local server listens.
/// The key goes with every request, so it never travels in clear text to
/// the public internet.
fn service_base(address: &str, allow_local_http: bool) -> Option<url::Url> {
    let mut url = url::Url::parse(address.trim()).ok()?;
    // Only the host and port identify the service; credentials belong in a
    // header, where logs never carry them.
    if url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| !host.is_empty())
    {
        url.set_fragment(None);
        return match url.scheme() {
            "https" => Some(url),
            "http" if allow_local_http && url.host_str().is_some_and(local_host) => Some(url),
            _ => None,
        };
    }
    None
}

/// Whether `host` names this machine, or one on its own network: loopback,
/// a private IPv4 range, or an IPv6 unique-local address. Link-local is
/// left out of both families, so the two agree: besides being unusable for
/// a server anyone would choose, `169.254.169.254` is a cloud metadata
/// service rather than one.
fn local_host(host: &str) -> bool {
    // An IPv6 host arrives in brackets, as a URL writes it.
    let host = host
        .strip_prefix('[')
        .unwrap_or(host)
        .trim_end_matches(']')
        .trim_end_matches('.');
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(host)) => {
            host.is_loopback()
                || host.octets()[0] == 10
                || (host.octets()[0] == 172 && (16..=31).contains(&host.octets()[1]))
                || host.octets()[..2] == [192, 168]
        }
        Ok(std::net::IpAddr::V6(host)) => {
            let first = host.segments()[0];
            host.is_loopback() || first & 0xfe00 == 0xfc00
        }
        Err(_) => false,
    }
}

/// Whether `name` is a model a request can name.
fn valid_model(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'&' | b'?'))
}

/// Whether `code` is a language tag a transcription request can carry
/// (such as `"fr"`, `"en"`, or `"en-US"`).
fn valid_language(code: &str) -> bool {
    (2..=35).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub provider: Provider,
    pub voice: String,
    pub key: Token,
    /// The API's base, such as `http://localhost:8000/v1`, for
    /// [`Provider::Custom`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The model to ask for, for [`Provider::Custom`]; empty means
    /// [`Provider::CUSTOM_MODEL`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Account {
    pub fn valid(&self) -> bool {
        (self.provider == Provider::Custom || self.key.valid())
            && (1..=96).contains(&self.voice.len())
            && self.voice_is_nameable()
            && (!self.provider.needs_address()
                || (self.base().is_some()
                    && self
                        .model
                        .as_deref()
                        .is_none_or(|model| model.is_empty() || valid_model(model))))
    }

    /// Whether a request can name this account's voice. The fixed providers
    /// put the voice in a URL path or query, where only path-safe characters
    /// survive; a service of the user's own reads it from the JSON body, and
    /// the voices its listings carry may include dots and other characters a
    /// path could not, so there the name only has to stay printable.
    fn voice_is_nameable(&self) -> bool {
        if self.provider == Provider::Custom {
            self.voice
                .bytes()
                .all(|b| b.is_ascii_graphic() || b == b' ' || b >= 0x80)
        } else {
            self.voice
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }
    }

    /// The service's API base, for a provider naming an address.
    pub fn base(&self) -> Option<url::Url> {
        self.address
            .as_deref()
            .and_then(|address| service_base(address, true))
    }

    /// The model a request names: the account's, or the default.
    pub fn model(&self) -> &str {
        self.model
            .as_deref()
            .filter(|model| !model.is_empty())
            .unwrap_or(Provider::CUSTOM_MODEL)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub has_account: bool,
    pub account: Option<Account>,
}

impl Offer {
    /// Whether the offer is one this computer honours. A provider that
    /// never travels to a phone never arrives from one either, so an offer
    /// naming it is refused outright rather than quietly saved: saving it
    /// would let a paired device point read-aloud speech at an address it
    /// chose.
    pub fn valid(&self) -> bool {
        self.account.as_ref().is_none_or(|account| {
            self.has_account && account.valid() && account.provider.pairable()
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub account: Option<Account>,
    pub wants_account: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: AskId,
    pub offer: Offer,
}

/// Cloud services that turn speech into text, the ones Moltis offers. The
/// names match the phone's, which keeps its own choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptionProvider {
    OpenAI,
    Groq,
    Deepgram,
    ElevenLabs,
    Mistral,
    Google,
    /// Any service with OpenAI's transcription API at its own address.
    Compatible,
}

impl TranscriptionProvider {
    pub const ALL: [Self; 7] = [
        Self::OpenAI,
        Self::Groq,
        Self::Deepgram,
        Self::ElevenLabs,
        Self::Mistral,
        Self::Google,
        Self::Compatible,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::OpenAI => "OpenAI",
            Self::Groq => "Groq",
            Self::Deepgram => "Deepgram",
            Self::ElevenLabs => "ElevenLabs",
            Self::Mistral => "Mistral",
            Self::Google => "Google Cloud",
            Self::Compatible => "OpenAI-compatible",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::OpenAI => "gpt-4o-mini-transcribe",
            Self::Groq => "whisper-large-v3-turbo",
            Self::Deepgram => "nova-3",
            Self::ElevenLabs => "scribe_v2",
            Self::Mistral => "voxtral-mini-latest",
            Self::Google => "latest_long",
            Self::Compatible => "whisper-1",
        }
    }

    /// Suggested transcription models for this provider, default first.
    pub fn model_choices(self) -> &'static [&'static str] {
        match self {
            Self::OpenAI => &["gpt-4o-mini-transcribe", "gpt-4o-transcribe", "whisper-1"],
            Self::Groq => &["whisper-large-v3-turbo", "whisper-large-v3"],
            Self::Deepgram => &["nova-3", "nova-2"],
            Self::ElevenLabs => &["scribe_v2", "scribe_v1"],
            Self::Mistral => &["voxtral-mini-latest"],
            Self::Google => &["latest_long", "latest_short"],
            Self::Compatible => &["whisper-1"],
        }
    }

    /// Models from this provider that use a realtime streaming protocol
    /// rather than record-and-transcribe, shown as a warning in settings.
    pub fn realtime_models(self) -> &'static [&'static str] {
        match self {
            Self::OpenAI => &[
                "gpt-realtime-2",
                "gpt-realtime-translate",
                "gpt-realtime-whisper",
            ],
            _ => &[],
        }
    }

    /// Whether the account names the service's address.
    pub fn needs_address(self) -> bool {
        self == Self::Compatible
    }

    /// The speaking voice's provider that also transcribes, so its key
    /// serves both.
    pub fn speaking(provider: Provider) -> Option<Self> {
        match provider {
            Provider::OpenAI => Some(Self::OpenAI),
            Provider::ElevenLabs => Some(Self::ElevenLabs),
            Provider::Deepgram => Some(Self::Deepgram),
            Provider::OpenRouter | Provider::Gemini | Provider::Custom => None,
        }
    }
}

/// A transcription service and the key to it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptionAccount {
    pub provider: TranscriptionProvider,
    pub model: String,
    pub key: Token,
    /// The API's base, such as `http://localhost:8000/v1`, for
    /// [`TranscriptionProvider::Compatible`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Optional language code (such as `"fr"` or `"en-US"`); `None` lets the
    /// provider auto-detect the spoken language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl TranscriptionAccount {
    pub fn valid(&self) -> bool {
        (self.provider == TranscriptionProvider::Compatible || self.key.valid())
            && valid_model(&self.model)
            && self
                .language
                .as_deref()
                .map(str::trim)
                .is_none_or(|code| code.is_empty() || valid_language(code))
            && (!self.provider.needs_address() || self.base().is_some())
    }

    /// The compatible service's base: HTTPS anywhere, or plain HTTP on this
    /// machine or its own network, matching [`Account::base`].
    pub fn base(&self) -> Option<url::Url> {
        self.address
            .as_deref()
            .and_then(|address| service_base(address, true))
    }

    /// The explicit language hint, if set and non-empty.
    pub fn language(&self) -> Option<&str> {
        self.language
            .as_deref()
            .map(str::trim)
            .filter(|code| !code.is_empty())
    }
}
