settings-voice-lead = Your provider generates AI speech from the text you choose to read and bills your account. Pairing copies the active voice and key to a device without a voice account.
settings-voice-provider = Speech provider
settings-voice-id = Voice ID
settings-voice-search-hint = Search voices...
settings-voice-api-key = API key
settings-voice-api-key-optional = API key (optional)
settings-voice-code = Authorization code from OpenRouter
settings-voice-sign-in = Sign in with OpenRouter
settings-voice-active = Using { $provider }
settings-voice-previewed = Preview finished
settings-voice-preview = Preview
settings-voice-save = Use This Voice
settings-voice-disconnect = Disconnect
settings-voice-disconnected = No cloud voice connected
settings-voice-wispr = To dictate with Wispr Flow on Mac or Windows, focus the chat composer and use your Flow shortcut.
settings-voice-read = Read aloud
settings-voice-choose = Choose Voice
settings-voice-refresh = Load My Voices
settings-voice-authorize = Finish Sign In
settings-voice-authorized = Connected. Preview the voice, then select Use This Voice.
settings-voice-change = Change
settings-voice-close = Close
settings-voice-providers = Choose a provider
settings-voice-in-use = In use
settings-voice-sign-in-or-key = Sign-in or API key
settings-voice-stop = Stop preview
settings-voice-stop-reading = Stop reading
settings-voice-transcription = Transcription
settings-voice-transcription-provider = Transcription provider
settings-voice-transcription-lead = Voice mode sends what you say to a cloud provider, which writes it down as the message.
# $provider is the speaking voice's provider, whose key also transcribes.
settings-voice-transcription-derived = Speaking voice's provider ({ $provider })
# $provider is the saved transcription provider's name and $model the model it uses.
settings-voice-transcription-active = Using { $provider } · { $model }
settings-voice-transcription-none = None — choose one to use voice mode
settings-voice-transcription-providers = Choose a transcription provider
settings-voice-key-and-address = Address, key optional
settings-voice-transcription-model = Model
settings-voice-transcription-address = Address
settings-voice-transcription-address-hint = Such as http://localhost:8000/v1
settings-voice-address = Address
settings-voice-address-hint = Such as http://localhost:8000/v1
settings-voice-model = Model
# Grouped sections of the Custom (OpenAI-compatible) speech dialog.
settings-voice-section-server = Server
settings-voice-section-access = Access
settings-voice-section-voice = Voice
# Lists the models and voices a service of the user's own offers.
settings-voice-discover = Discover Models
# The short report Discover leaves in the settings notice. The labels are
# the app's; the model and voice names are arguments, in the service's words.
settings-voice-discover-no-models = No models listed
# $models names the models that can speak.
settings-voice-discover-speech = Speech: { $models }
# $models names the models that write down speech.
settings-voice-discover-transcription = Transcription: { $models }
# $count is how many models the service lists, none of them for speech or transcription.
settings-voice-discover-none-capable = { $count ->
        [one] { $count } model, none for speech or transcription
       *[other] { $count } models, none for speech or transcription
    }
settings-voice-discover-no-voices = Voices: the server lists none
# $voices names the voices the service offers.
settings-voice-discover-voices = Voices: { $voices }
# A speaking voice at an address of the user's own, such as a local model server.
settings-voice-custom-note = Any service answering OpenAI's speech API. Give its base address and the model it serves; leave Model empty for tts-1. Plain HTTP works only for a machine on your own network, and the key may be empty where the server asks for none.
# $provider is the chosen transcription provider's name.
settings-voice-transcription-footer = What you say in voice mode goes to { $provider } as audio and uses your credits. The key stays on this computer.
settings-voice-transcription-save = Use This Provider
settings-voice-elevenlabs-not-id = This looks like the key's ID. Paste the key itself, which starts with sk_: ElevenLabs shows it only once, when the key is created.
settings-voice-elevenlabs-permissions = If you restrict the key on ElevenLabs, allow Text to Speech, and Voices: Read for Load My Voices. Voice mode transcribing with ElevenLabs also needs Speech to Text.
settings-voice-gemini-key = Create a Gemini API key in Google AI Studio (https://aistudio.google.com/apikey). On the free tier, Google may use what you send to improve its products.
settings-voice-transcription-elevenlabs-permissions = If you restrict the key on ElevenLabs, allow Speech to Text.
settings-voice-transcription-language = Language
settings-voice-transcription-language-hint = Auto-detect (e.g. fr, en)
# $models names OpenAI's Realtime models, which this record-then-transcribe setting cannot use.
settings-voice-transcription-realtime-note = { $models } use OpenAI's Realtime API, which streams audio live; they do not work here, where voice mode records first and then transcribes.
# $count is how many models the service lists, none of them for transcription.
settings-voice-transcription-discover-none = { $count ->
        [one] { $count } model, none for transcription
       *[other] { $count } models, none for transcription
    }
# A transcription service at an address of the user's own, such as a local Whisper server.
settings-voice-transcription-compatible-note = Any service answering OpenAI's transcription API, such as a local Whisper server. Plain HTTP works only for a machine on your own network, and the key may be empty where the server asks for none.
# Records a few seconds from the microphone and transcribes them with the edited provider.
settings-voice-transcription-test = Test
settings-voice-transcription-test-stop = Stop
settings-voice-transcription-test-busy = Transcribing…
settings-voice-transcription-test-recording = Speak now, then click Stop.
# $text is what the provider wrote down, in its own words.
settings-voice-transcription-test-heard = Transcribed: "{ $text }"
settings-voice-transcription-test-silent = Heard nothing. Check the microphone, then speak a little longer.
settings-voice-speaking = Speaking
# $provider is the speaking voice's provider and $voice is the chosen voice's name.
settings-voice-speaking-summary = { $provider } · voice { $voice }
# $provider is the custom speech provider, $model is the chosen model, and $voice is the voice name.
settings-voice-speaking-summary-custom = { $provider } · { $model } · voice { $voice }
settings-voice-speaking-empty = Choose a cloud or local OpenAI-compatible provider to read replies aloud.
settings-voice-status-connected = Connected
settings-voice-status-not-set = Not set
settings-voice-status-ready = Ready
settings-voice-status-derived = Inherited
settings-voice-status-none = None
settings-voice-setup = Set up…
settings-voice-handoff = Phone handoff
settings-voice-handoff-auto-description = Pairing a phone without a voice account copies your active speech voice and key automatically.
settings-voice-handoff-auto = Automatic
settings-voice-handoff-local-description = Custom speech servers stay on this computer and are not copied to paired phones.
settings-voice-handoff-local = This computer only
# $provider is the transcription provider and $model is the chosen model.
settings-voice-transcription-summary-auto = { $provider } · { $model } · auto-detect language
# $provider is the transcription provider, $model is the chosen model, and $language is the ISO language code.
settings-voice-transcription-summary-lang = { $provider } · { $model } · { $language }
settings-voice-transcription-test-mic = Test mic
