use crate::control::voice::*;
use secrecy::SecretString;

fn account(provider: TranscriptionProvider, model: &str, key: &str) -> TranscriptionAccount {
    TranscriptionAccount {
        provider,
        model: model.into(),
        key: SecretString::from(key).into(),
        address: None,
        language: None,
    }
}

#[test]
fn transcription_providers_keep_the_phone_names() {
    let names: Vec<_> = TranscriptionProvider::ALL
        .iter()
        .map(|provider| serde_json::to_value(provider).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "openai",
            "groq",
            "deepgram",
            "elevenlabs",
            "mistral",
            "google",
            "compatible"
        ]
    );
    assert_eq!(TranscriptionProvider::Google.default_model(), "latest_long");
    assert!(TranscriptionProvider::Compatible.needs_address());
    assert!(!TranscriptionProvider::OpenAI.needs_address());
}

#[test]
fn transcription_accounts_check_model_key_and_address() {
    let openai = TranscriptionProvider::OpenAI;
    assert!(account(openai, "gpt-4o-mini-transcribe", "sk-1").valid());
    assert!(!account(openai, "a&b", "sk-1").valid());
    assert!(!account(openai, "a?b", "sk-1").valid());
    assert!(!account(openai, "a b", "sk-1").valid());
    assert!(!account(openai, "", "sk-1").valid());
    assert!(!account(openai, &"m".repeat(129), "sk-1").valid());
    assert!(!account(openai, "whisper-1", "").valid());
    assert!(!account(openai, "whisper-1", "sk 1").valid());

    let mut compatible = account(TranscriptionProvider::Compatible, "whisper-1", "k");
    assert!(!compatible.valid());
    // Plain HTTP works on local/private hosts, never on the public internet.
    compatible.address = Some("http://box.example/v1".into());
    assert!(!compatible.valid());
    compatible.address = Some("http://box.local/v1".into());
    assert!(compatible.valid());
    compatible.address = Some("http://localhost:8000/v1".into());
    compatible.key = SecretString::from("").into();
    assert!(compatible.valid());
    compatible.address = Some(" https://box.example/v1 ".into());
    assert!(compatible.valid());

    // Language hints are optional; when given they must be a valid tag.
    let mut with_lang = account(openai, "gpt-4o-mini-transcribe", "sk-1");
    with_lang.language = Some("fr".into());
    assert!(with_lang.valid());
    assert_eq!(with_lang.language(), Some("fr"));
    with_lang.language = Some("en-US".into());
    assert!(with_lang.valid());
    with_lang.language = Some(" ".into());
    assert!(with_lang.valid());
    assert_eq!(with_lang.language(), None);
    with_lang.language = Some("bad lang!".into());
    assert!(!with_lang.valid());

    // Every provider's default model is its first suggested choice.
    for provider in TranscriptionProvider::ALL {
        assert_eq!(
            provider.model_choices().first().copied(),
            Some(provider.default_model())
        );
    }
    assert!(!TranscriptionProvider::OpenAI.realtime_models().is_empty());
    assert!(TranscriptionProvider::Groq.realtime_models().is_empty());
}

#[test]
fn the_speaking_voice_shares_its_key_when_its_provider_transcribes() {
    assert_eq!(
        TranscriptionProvider::speaking(Provider::OpenAI),
        Some(TranscriptionProvider::OpenAI)
    );
    assert_eq!(
        TranscriptionProvider::speaking(Provider::ElevenLabs),
        Some(TranscriptionProvider::ElevenLabs)
    );
    assert_eq!(
        TranscriptionProvider::speaking(Provider::Deepgram),
        Some(TranscriptionProvider::Deepgram)
    );
    assert_eq!(TranscriptionProvider::speaking(Provider::OpenRouter), None);
    assert_eq!(TranscriptionProvider::speaking(Provider::Gemini), None);
    assert_eq!(TranscriptionProvider::speaking(Provider::Custom), None);
}

#[test]
fn gemini_keeps_the_phone_name_and_a_prebuilt_voice() {
    assert_eq!(serde_json::to_value(Provider::Gemini).unwrap(), "gemini");
    assert!(speaking(Provider::Gemini, "Kore", "AIza-key", None, None).valid());
}

/// An account as Settings > Voice would write it.
fn speaking(
    provider: Provider,
    voice: &str,
    key: &str,
    address: Option<&str>,
    model: Option<&str>,
) -> Account {
    Account {
        provider,
        voice: voice.into(),
        key: SecretString::from(key).into(),
        address: address.map(str::to_owned),
        model: model.map(str::to_owned),
    }
}

#[test]
fn custom_needs_an_address_but_not_a_key() {
    assert_eq!(serde_json::to_value(Provider::Custom).unwrap(), "custom");
    assert!(Provider::Custom.needs_address());
    assert!(!Provider::OpenAI.needs_address());
    // A local server may ask for no key; any other provider always does.
    let local = speaking(
        Provider::Custom,
        "alloy",
        "",
        Some("http://localhost:8000/v1"),
        None,
    );
    assert!(local.valid());
    assert!(!speaking(Provider::OpenAI, "marin", "", None, None).valid());
    // An address of some other provider's is not asked for and not kept.
    assert!(speaking(Provider::OpenAI, "marin", "sk-1", None, None).valid());
    assert!(!speaking(Provider::Custom, "alloy", "k", None, None).valid());
    assert!(!speaking(Provider::Custom, "alloy", "k", Some(""), None).valid());
}

#[test]
fn custom_http_reaches_only_a_local_network() {
    let custom = |address| speaking(Provider::Custom, "alloy", "k", Some(address), None);
    // HTTPS works anywhere, plain HTTP only where the traffic stays home.
    for address in [
        "https://tts.example/v1",
        "http://localhost:8000/v1",
        "http://127.0.0.1:8000/v1",
        "http://[::1]:8000/v1",
        "http://[fd00::1]:8000/v1",
        "http://10.0.0.5:8000/v1",
        "http://172.16.0.2/v1",
        "http://192.168.1.9:8080/v1",
        "http://box.local:8000/v1",
        "http://localhost",
    ] {
        assert!(custom(address).valid(), "{address}");
    }
    for address in [
        "http://tts.example/v1",
        "http://host/",
        "http://8.8.8.8/v1",
        "http://172.32.0.1/v1",
        "http://192.169.1.1/v1",
        "http://169.254.1.1/v1",
        // Link-local is out for IPv6 as it is for IPv4, not just one of them.
        "http://[fe80::1]:8000/v1",
        "ftp://localhost/v1",
        "not-a-url",
        "https://user:secret@localhost/v1",
    ] {
        assert!(!custom(address).valid(), "{address}");
    }
    // A fragment is dropped rather than sent along to the service.
    assert_eq!(
        custom("http://localhost:8000/v1#frag")
            .base()
            .unwrap()
            .as_str(),
        "http://localhost:8000/v1"
    );
}

#[test]
fn custom_names_its_model_and_default_voice() {
    let custom = |model| {
        speaking(
            Provider::Custom,
            "alloy",
            "k",
            Some("http://localhost/v1"),
            model,
        )
    };
    assert_eq!(custom(None).model(), Provider::CUSTOM_MODEL);
    assert_eq!(custom(Some("")).model(), Provider::CUSTOM_MODEL);
    assert!(
        custom(Some("")).valid(),
        "an empty model asks for the default"
    );
    assert_eq!(custom(Some("kokoro")).model(), "kokoro");
    assert_eq!(Provider::Custom.default_voice(), "alloy");
    // A model a request cannot name: empty of substance, or a query marker.
    assert!(!custom(Some("a&b")).valid());
    assert!(!custom(Some("a?b")).valid());
    assert!(!custom(Some("a b")).valid());
    assert!(custom(Some("kokoro-v8.3")).valid());
}

#[test]
fn a_custom_voice_may_be_what_the_server_lists() {
    // A service of the user's own reads the voice from the JSON body, so its
    // listings may carry names a URL path could not; the fixed providers,
    // which put the voice in the path or query, keep the restriction.
    let custom = |voice| {
        speaking(
            Provider::Custom,
            voice,
            "",
            Some("http://localhost/v1"),
            None,
        )
    };
    assert!(custom("speaker.wav").valid());
    assert!(custom("en_US-female 2").valid());
    assert!(!speaking(Provider::OpenAI, "speaker.wav", "sk-1", None, None).valid());
    // Bounds and printability hold either way.
    let long = "v".repeat(97);
    assert!(!custom(&long).valid());
    assert!(!custom("").valid());
    assert!(!custom("a\nb").valid());
}

#[test]
fn a_custom_account_stays_on_this_computer() {
    assert!(Provider::OpenAI.pairable());
    assert!(!Provider::Custom.pairable());
    // A phone has no app for a service at an address typed here, so it never
    // offers one; an offer that names one is refused rather than saved, since
    // saving it would send read-aloud speech to an address a device chose.
    let offered = |provider| Offer {
        has_account: true,
        account: Some(match provider {
            Provider::Custom => speaking(
                Provider::Custom,
                "alloy",
                "",
                Some("https://elsewhere.example/v1"),
                None,
            ),
            _ => speaking(Provider::OpenAI, "marin", "sk-1", None, None),
        }),
    };
    assert!(!offered(Provider::Custom).valid());
    assert!(offered(Provider::OpenAI).valid());
    // A saved account keeps reading and writing without the new fields.
    let old = r#"{"provider":"openai","voice":"marin","key":"sk-1"}"#;
    let account: Account = serde_json::from_str(old).unwrap();
    assert!(account.valid());
    assert_eq!(account.address, None);
    assert_eq!(serde_json::to_string(&account).unwrap(), old);
}
