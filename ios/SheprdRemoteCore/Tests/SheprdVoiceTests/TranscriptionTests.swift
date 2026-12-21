import Foundation
import Testing
@testable import SheprdVoice

/// Turning what was said into text with a cloud provider.
struct TranscriptionTests {
    private let audio = WAV(rate: 16000, floats: [0, 0.5, -0.5, 1, -1])

    @Test func theWAVHeaderDescribesItsSamples() {
        let data = audio.data
        #expect(data.count == 44 + 10)
        #expect(String(decoding: data.prefix(4), as: UTF8.self) == "RIFF")
        #expect(data[24..<28].withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) } == 16000)
        #expect(data[40..<44].withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) } == 10)
        #expect(audio.samples[6..<8].withUnsafeBytes { $0.loadUnaligned(as: Int16.self) } == Int16.max)
    }

    @Test func openAIStyleProvidersPostAFormWithTheModel() throws {
        for (provider, host) in [(TranscriptionProvider.openai, "api.openai.com"), (.groq, "api.groq.com"), (.mistral, "api.mistral.ai")] {
            let request = try TranscriptionAccount(provider: provider, key: "sk-1").request(audio: audio, language: "fr")
            #expect(request.url?.host() == host)
            #expect(request.url?.path().hasSuffix("/audio/transcriptions") == true)
            #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer sk-1")
            let body = String(decoding: request.httpBody ?? Data(), as: UTF8.self)
            #expect(body.contains("name=\"model\"\r\n\r\n\(provider.defaultModel)\r\n"))
            #expect(body.contains("name=\"language\"\r\n\r\nfr\r\n"))
            #expect(body.contains("filename=\"speech.wav\""))
        }
    }

    @Test func eachProviderAuthenticatesItsOwnWay() throws {
        let eleven = try TranscriptionAccount(provider: .elevenlabs, key: "k").request(audio: audio, language: nil)
        #expect(eleven.value(forHTTPHeaderField: "xi-api-key") == "k")
        #expect(String(decoding: eleven.httpBody ?? Data(), as: UTF8.self).contains("name=\"model_id\"\r\n\r\nscribe_v2"))

        let deepgram = try TranscriptionAccount(provider: .deepgram, key: "k").request(audio: audio, language: "en")
        #expect(deepgram.value(forHTTPHeaderField: "Authorization") == "Token k")
        let deepgramItems = URLComponents(url: deepgram.url!, resolvingAgainstBaseURL: false)?.queryItems ?? []
        #expect(deepgramItems.contains(URLQueryItem(name: "model", value: "nova-3")))
        #expect(deepgramItems.contains(URLQueryItem(name: "language", value: "en")))
        #expect(!deepgramItems.contains(where: { $0.name == "detect_language" }))
        #expect(deepgram.httpBody == audio.data)

        let deepgramAuto = try TranscriptionAccount(provider: .deepgram, key: "k").request(audio: audio, language: nil)
        let deepgramAutoItems = URLComponents(url: deepgramAuto.url!, resolvingAgainstBaseURL: false)?.queryItems ?? []
        #expect(deepgramAutoItems.contains(URLQueryItem(name: "detect_language", value: "true")))
        #expect(!deepgramAutoItems.contains(where: { $0.name == "language" }))

        let google = try TranscriptionAccount(provider: .google, key: "k").request(audio: audio, language: nil)
        #expect(google.value(forHTTPHeaderField: "X-Goog-Api-Key") == "k")
        #expect(google.url?.query() == nil)
        let json = try JSONSerialization.jsonObject(with: google.httpBody ?? Data()) as? [String: Any]
        #expect((json?["config"] as? [String: Any])?["sampleRateHertz"] as? Int == 16000)
    }

    @Test func recordedModelsStartWithTheDefaultAndExcludeRealtimeModels() {
        #expect(TranscriptionProvider.openai.modelChoices == ["gpt-4o-mini-transcribe", "gpt-4o-transcribe", "whisper-1"])
        #expect(TranscriptionProvider.openai.realtimeModels == ["gpt-realtime-2", "gpt-realtime-translate", "gpt-realtime-whisper"])
        for provider in TranscriptionProvider.allCases {
            let account = TranscriptionAccount(provider: provider, model: "", key: "k")
            #expect(provider.modelChoices.first == account.model)
            #expect(Set(provider.modelChoices).isDisjoint(with: provider.realtimeModels))
            if provider != .openai { #expect(provider.realtimeModels.isEmpty) }
        }
    }

    @Test func olderAccountsAutoDetectAndLanguageOverridesRoundTrip() throws {
        let old = Data(#"{"provider":"openai","model":"whisper-1","key":"k"}"#.utf8)
        var account = try JSONDecoder().decode(TranscriptionAccount.self, from: old)
        #expect(account.language == nil)
        let automatic = try account.request(audio: audio, language: nil)
        #expect(!String(decoding: automatic.httpBody ?? Data(), as: UTF8.self).contains("name=\"language\""))
        account.language = "fr-CA"
        let saved = try JSONEncoder().encode(account)
        #expect(try JSONDecoder().decode(TranscriptionAccount.self, from: saved) == account)
        let explicit = try account.request(audio: audio, language: nil)
        #expect(String(decoding: explicit.httpBody ?? Data(), as: UTF8.self).contains("name=\"language\"\r\n\r\nfr-CA\r\n"))
    }

    @Test func onlyGoogleDefaultsToTheSystemLanguage() throws {
        let system = Locale(identifier: "pt_BR")
        for provider in TranscriptionProvider.allCases {
            var account = TranscriptionAccount(provider: provider, key: "k", language: "")
            #expect(account.language == nil)
            let fallback = account.effectiveLanguage(system: system)
            #expect(fallback == (provider == .google ? "pt-BR" : nil))
            if provider == .google {
                let request = try account.request(audio: audio, language: fallback)
                let json = try JSONSerialization.jsonObject(with: request.httpBody ?? Data()) as? [String: Any]
                #expect((json?["config"] as? [String: Any])?["languageCode"] as? String == "pt-BR")
            }
            account.language = "zh-Hant"
            #expect(account.effectiveLanguage(system: system) == "zh-Hant")
        }
    }

    @Test func languageTagsAreBoundedASCII() {
        let account = TranscriptionAccount(provider: .openai, key: "k")
        for tag in ["en", "es-419", "fr_CA", String(repeating: "a", count: 35)] {
            #expect(TranscriptionAccount(provider: .openai, key: "k", language: tag).valid)
        }
        for tag in ["x", "fr CA", "fr&", "éé", "en\r\n", String(repeating: "a", count: 36)] {
            #expect(!TranscriptionAccount(provider: .openai, key: "k", language: tag).valid)
            #expect(throws: TranscriptionFailure.invalid) { try account.request(audio: audio, language: tag) }
        }
    }

    @Test func localCompatibleServersCanUseHTTPWithoutAKey() throws {
        for host in ["localhost:8000", "BOX.local", "127.0.0.1", "10.1.2.3", "172.16.0.1",
                     "172.31.255.254", "192.168.0.2", "[::1]", "[fd00::1]"] {
            let account = TranscriptionAccount(provider: .compatible, model: "local-model", key: "", address: "http://\(host)/v1")
            #expect(account.valid, "\(host)")
            let request = try account.request(audio: audio, language: nil)
            #expect(request.url?.path() == "/v1/audio/transcriptions")
            #expect(request.value(forHTTPHeaderField: "Authorization") == nil)
            #expect(String(decoding: request.httpBody ?? Data(), as: UTF8.self).contains("local-model"))
        }
    }

    @Test func compatibleServersRejectPublicHTTPAndInvalidAddresses() {
        for address in ["", "ftp://localhost", "http://example.org", "http://box.local.example.org",
                        "http://localhost@example.org", "http://8.8.8.8", "http://172.15.0.1", "http://172.32.0.1",
                        "http://192.169.1.1", "http://[2001:db8::1]"] {
            let account = TranscriptionAccount(provider: .compatible, key: "", address: address)
            #expect(!account.valid, "\(address)")
            #expect(throws: TranscriptionFailure.invalid) { try account.request(audio: audio, language: nil) }
        }
    }

    @Test func aCompatibleServiceUsesTheSuppliedKey() throws {
        let account = TranscriptionAccount(provider: .compatible, key: "k", address: "https://box.example/v1")
        let request = try account.request(audio: audio, language: nil)
        #expect(request.url?.absoluteString == "https://box.example/v1/audio/transcriptions")
        #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer k")
        #expect(!TranscriptionAccount(provider: .openai, model: "a&b", key: "k").valid)
        for provider in TranscriptionProvider.allCases where provider != .compatible {
            #expect(!TranscriptionAccount(provider: provider, key: "").valid)
        }
    }

    @Test func answersAreReadPerProvider() throws {
        let openai = TranscriptionAccount(provider: .openai, key: "k")
        #expect(try openai.text(from: Data(#"{"text":" Did CI pass? "}"#.utf8)) == "Did CI pass?")
        let deepgram = TranscriptionAccount(provider: .deepgram, key: "k")
        #expect(try deepgram.text(from: Data(#"{"results":{"channels":[{"alternatives":[{"transcript":"hello"}]}]}}"#.utf8)) == "hello")
        let google = TranscriptionAccount(provider: .google, key: "k")
        #expect(try google.text(from: Data(#"{"results":[{"alternatives":[{"transcript":"one"}]},{"alternatives":[{"transcript":"two"}]}]}"#.utf8)) == "one two")
        #expect(try google.text(from: Data("{}".utf8)) == "")
        #expect(throws: TranscriptionFailure.unreadable) { try openai.text(from: Data("{}".utf8)) }
    }
}

/// Why a provider refused, from its error body.
struct ProviderMessageTests {
    @Test func eachProvidersErrorShapeIsRead() {
        func read(_ json: String) -> String? { ProviderMessage.read(Data(json.utf8)) }
        #expect(read(#"{"detail":{"status":"invalid_uid","message":"An invalid ID has been received"}}"#) == "An invalid ID has been received")
        #expect(read(#"{"detail":"Not found"}"#) == "Not found")
        #expect(read(#"{"error":{"message":"Invalid file format."}}"#) == "Invalid file format.")
        #expect(read(#"{"err_code":"INVALID_AUTH","err_msg":"Invalid credentials."}"#) == "Invalid credentials.")
        #expect(read("plain words") == "plain words")
        #expect(read("<html>bad gateway</html>") == nil)
        #expect(read("") == nil)
    }
}

struct ElevenLabsKeyTests {
    @Test func onlyAKeyStartingWithSkIsTakenForAKey() {
        #expect(!ElevenLabsKey.looksLikeID("sk_0123abcd"))
        #expect(!ElevenLabsKey.looksLikeID(""))
        #expect(ElevenLabsKey.looksLikeID("5f2c0e1a9b7d4c3e8f6a1b2c3d4e5f60"))
    }
}
