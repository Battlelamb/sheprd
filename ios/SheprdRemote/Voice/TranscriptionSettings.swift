import SheprdVoice
import SwiftUI

/// Settings > Voice > Transcription: who writes down what is said in voice
/// mode. The phone always shows the words as they come; a provider, when
/// chosen, writes the message that is sent.
struct TranscriptionSettings: View {
    @State private var saved: TranscriptionAccount?
    @State private var problem = ""

    var body: some View {
        Section {
            NavigationLink {
                TranscriptionProviderPage(saved: $saved)
            } label: {
                LabeledContent("Transcribe With", value: saved.map { "\($0.provider.name) · \($0.model)" } ?? "Apple, on this phone")
            }
            .accessibilityIdentifier("transcription-provider")
            if !problem.isEmpty { Text(problem).font(.footnote) }
        } header: {
            Text("Transcription")
        } footer: {
            Text("For voice mode in chats. A cloud provider can catch names and code words the phone misses; it adds a moment before each message goes.")
        }
        .onAppear {
            do { saved = try TranscriptionAccount.load() }
            catch { problem = error.localizedDescription }
        }
    }
}

private struct TranscriptionProviderPage: View {
    @Environment(AppModel.self) private var app
    @Binding var saved: TranscriptionAccount?
    @State private var provider: TranscriptionProvider?
    @State private var key = ""
    @State private var model = ""
    @State private var language = ""
    @State private var address = ""
    @State private var message = ""
    @Environment(\.dismiss) private var dismiss

    private var account: TranscriptionAccount? {
        provider.map {
            TranscriptionAccount(provider: $0, model: model.trimmingCharacters(in: .whitespaces),
                                 key: key.trimmingCharacters(in: .whitespacesAndNewlines),
                                 address: $0.needsAddress ? address : nil,
                                 language: language.trimmingCharacters(in: .whitespacesAndNewlines))
        }
    }

    var body: some View {
        Form {
            Section {
                Picker("Provider", selection: $provider) {
                    Text("Apple, on this phone").tag(TranscriptionProvider?.none)
                    ForEach(TranscriptionProvider.allCases, id: \.self) { option in
                        Text(option.name).tag(Optional(option))
                    }
                }
                .pickerStyle(.inline)
                .labelsHidden()
            }
            if let provider {
                Section {
                    SecureField(provider == .compatible ? "API key (optional)" : "API key", text: $key)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                    if provider == .elevenlabs && ElevenLabsKey.looksLikeID(key) {
                        Label(ElevenLabsKey.notTheID, systemImage: "exclamationmark.triangle.fill")
                            .font(.footnote).foregroundStyle(.orange)
                    }
                    Menu {
                        ForEach(provider.modelChoices, id: \.self) { choice in
                            Button(choice) { model = choice }
                        }
                    } label: {
                        LabeledContent("Model", value: provider.modelChoices.contains(model) ? model :
                            (model.isEmpty ? provider.defaultModel : "Custom"))
                    }
                    LabeledContent("Model ID") {
                        TextField("Model", text: $model, prompt: Text(provider.defaultModel))
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                            .multilineTextAlignment(.trailing).foregroundStyle(.secondary)
                    }
                    LabeledContent("Language") {
                        TextField("Language", text: $language, prompt: Text("Auto-detect"))
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                            .multilineTextAlignment(.trailing).foregroundStyle(.secondary)
                    }
                    if provider.needsAddress {
                        TextField("Address, such as http://localhost:8000/v1", text: $address)
                            .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    }
                } footer: {
                    VStack(alignment: .leading, spacing: 6) {
                        if provider == .elevenlabs { Text(ElevenLabsKey.listeningPermissions) }
                        if !provider.realtimeModels.isEmpty {
                            Text("OpenAI realtime models (\(provider.realtimeModels.joined(separator: ", "))) use a different endpoint and can’t transcribe recordings here.")
                        }
                        if provider == .google {
                            Text("Google uses the phone’s language when Language is empty.")
                        }
                        Text("Enter a language code such as en or fr-CA, or leave it blank.")
                        if provider == .compatible {
                            Text("Use HTTPS unless the server is on localhost or your local network. HTTP sends audio and any API key without encryption.")
                        } else {
                            Text("What you say in voice mode goes to \(provider.name) as audio and uses your credits. The key stays on this phone.")
                        }
                    }
                }
            }
            Section {
                Button(provider == nil ? "Use the Phone" : "Use \(provider?.name ?? "")") {
                    do {
                        try TranscriptionAccount.save(account)
                        saved = account
                        dismiss()
                    } catch {
                        message = error.localizedDescription
                        app.fleet.reportVoice("transcription \(provider?.name ?? "Apple") save: \(error.localizedDescription)")
                    }
                }
                .disabled(account == saved || (provider != nil && account?.valid != true))
                if !message.isEmpty { Text(message).font(.footnote) }
            }
        }
        .navigationTitle("Transcription")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear {
            provider = saved?.provider
            fill()
        }
        .onChange(of: provider) { fill() }
    }

    /// The saved account's details for its provider, else the speaking
    /// voice's key when it is an account with the same provider.
    private func fill() {
        message = ""
        language = saved?.provider == provider ? saved?.language ?? "" : ""
        if let saved, saved.provider == provider {
            key = saved.key
            model = saved.model == saved.provider.defaultModel ? "" : saved.model
            address = saved.address ?? ""
            return
        }
        model = ""
        address = ""
        let speaking = try? SpeechAccount.load()
        key = speaking.flatMap { $0.provider.rawValue == provider?.rawValue ? $0.key : nil } ?? ""
    }
}
