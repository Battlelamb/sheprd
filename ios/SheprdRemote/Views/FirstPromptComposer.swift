import PhotosUI
import SheprdRemoteCore
import SwiftUI
import UIKit

/// A new workspace's first prompt, in the chat's own composer pinned below
/// the form: the same + sheet (photos, camera, clipboard, commands, shortcuts,
/// and skills), inline `/` completion, dictation, and the arrow that creates
/// the workspace. The pictures are kept here and uploaded on Create.
struct FirstPromptComposer: View {
    /// As many as the chat composer takes.
    static let limit = 4

    @Environment(AppModel.self) private var model
    let device: String?
    let agent: String
    let folder: String?
    let repository: NewSources.Repository?
    @Binding var prompt: String
    @Binding var pictures: [PreparedImage]
    /// Whether the form holds what Create needs.
    let ready: Bool
    let create: () -> Void

    @AppStorage("composerPaletteTab") private var tab = ComposerChoice.Tab.commands
    @State private var browsing = false
    @State private var selected: ComposerPalette.Action?
    @State private var commands: [SlashCommand] = []
    @State private var focused = false
    @State private var composing = false
    @State private var insertion: Int?
    @State private var problem: String?
    @State private var picks: [PhotosPickerItem] = []
    @State private var choosing = false
    @State private var taking = false
    @State private var clipboardHasImage = UIPasteboard.general.hasImages
    @State private var dictation = Dictation()
    /// What was typed before dictating, which the words follow.
    @State private var beforeDictation = ""
    /// Ignores late dictation updates after the user replaces the prompt from the + sheet.
    @State private var ignoreDictation = false

    private var agentName: String { agent.isEmpty ? "Agent" : agent }

    private var choices: [ComposerChoice] {
        ComposerChoice.choices(commands: commands, shortcuts: model.shortcuts.offered,
                               session: false, model: false)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if focused, !composing, !dictation.active, let query = ComposerChoice.slashQuery(prompt) {
                SlashResults(choices: choices, query: query, busy: false,
                             browse: { tab = $0; browse() }, pick: pick)
            }
            if !pictures.isEmpty { pictureStrip }
            if let problem {
                Text(problem).font(.footnote).foregroundStyle(.secondary).padding(.horizontal, 4)
            }
            if case let .failed(reason) = dictation.phase {
                Text(reason).font(.footnote).foregroundStyle(.secondary).padding(.horizontal, 4)
            }
            // One capsule, as the chat's: + at its start, then the text,
            // then dictation or the arrow at its end.
            HStack(alignment: .bottom, spacing: 2) {
                attachMenu
                ComposerField(placeholder: "First prompt…", text: $prompt, focused: $focused,
                              composing: $composing, insertion: $insertion) { images in
                    for image in images { add(image) }
                }
                .padding(.leading, 2).padding(.vertical, 11)
                trailingButton
            }
            .padding(2)
            .glassEffect(.regular, in: .rect(cornerRadius: Tokens.Radius.lg))
        }
        // No bar behind it: the form shows through the glass, as a chat
        // shows through its composer.
        .padding(.horizontal, 16).padding(.top, 10).padding(.bottom, 6)
        .photosPicker(isPresented: $choosing, selection: $picks, maxSelectionCount: Self.limit - pictures.count, matching: .images)
        .fullScreenCover(isPresented: $taking) {
            CameraPicker { image in if let image { add(image) } }.ignoresSafeArea()
        }
        .onChange(of: picks) {
            let chosen = picks
            guard !chosen.isEmpty else { return }
            picks = []
            Task {
                for item in chosen {
                    if let data = try? await item.loadTransferable(type: Data.self), let image = UIImage(data: data) {
                        add(image)
                    }
                }
            }
        }
        .onChange(of: dictation.text) { _, words in
            guard !ignoreDictation, dictation.active || !words.isEmpty else { return }
            prompt = beforeDictation.isEmpty ? words : beforeDictation + " " + words
        }
        .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)) { _ in
            clipboardHasImage = UIPasteboard.general.hasImages
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
            clipboardHasImage = UIPasteboard.general.hasImages
        }
        .task(id: commandLookupKey) {
            if let device {
                commands = await model.fleet.knownCommands(
                    device: device, agent: agentName, folder: folder, repository: repository
                )
            } else {
                commands = []
            }
        }
        .onDisappear { Task { await dictation.stop() } }
    }

    private var commandLookupKey: String {
        let repo = repository.map { "\($0.host)/\($0.owner)/\($0.repo)" } ?? ""
        return "\(device ?? "")|\(agentName)|\(folder ?? "")|\(repo)"
    }

    private var full: Bool { pictures.count >= Self.limit }

    private func browse() {
        clipboardHasImage = UIPasteboard.general.hasImages
        focused = false
        browsing = true
    }

    private var attachMenu: some View {
        Button(action: browse) {
            Image(systemName: "plus").font(.title2)
                .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Add photos, context, commands, shortcuts or skills")
        .sheet(isPresented: $browsing, onDismiss: applySelection) {
            ComposerPalette(agent: agentName, choices: choices, full: full,
                            paste: clipboardHasImage, context: false,
                            busy: false, tab: $tab) {
                selected = $0
                browsing = false
            }
        }
    }

    // Present a picker only after UIKit has dismissed the sheet.
    private func applySelection() {
        defer { selected = nil }
        guard let selected else { return }
        switch selected {
        case .photos: choosing = true
        case .camera: taking = true
        case .paste:
            for image in UIPasteboard.general.images ?? [] { add(image) }
        case .context: break
        case .pick(let row): pick(row)
        }
    }

    private func pick(_ row: ComposerChoice) {
        guard choices.contains(row) else { return }
        guard let text = row.applying(to: prompt, agent: agentName, hasAttachments: !pictures.isEmpty) else {
            problem = "Send or clear your draft and attachments before using \(row.title)."
            return
        }
        if dictation.active {
            ignoreDictation = true
            Task {
                await dictation.stop()
                dictation.reset()
            }
        } else if !dictation.text.isEmpty {
            ignoreDictation = true
            dictation.reset()
        }
        problem = nil
        if let shortcut = row.shortcut { model.shortcuts.recordUse(shortcut.id) }
        prompt = text
        insertion = prompt.utf16.count
        focused = true
    }

    /// Dictate while nothing is written, as in a chat; then the arrow,
    /// which creates the workspace.
    @ViewBuilder
    private var trailingButton: some View {
        if dictation.active {
            Button {
                Task { await dictation.stop() }
            } label: {
                Image(systemName: dictation.phase == .preparing ? "ellipsis" : "stop.fill")
                    .symbolEffect(.pulse, isActive: dictation.phase == .listening)
            }
            .buttonStyle(ComposerCircleStyle(fill: .red, ink: .white))
            .accessibilityLabel("Stop dictating")
        } else if prompt.isEmpty && pictures.isEmpty {
            Button {
                ignoreDictation = false
                beforeDictation = prompt
                Task { await dictation.start() }
            } label: {
                Image(systemName: "mic").font(.title3).foregroundStyle(.secondary)
                    .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS).contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dictate")
        } else {
            Button(action: create) {
                Image(systemName: "arrow.up")
            }
            .buttonStyle(ComposerCircleStyle())
            .disabled(!ready)
            .accessibilityLabel("Create")
        }
    }

    private var pictureStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(pictures.indices, id: \.self) { index in
                    Image(uiImage: pictures[index].thumbnail).resizable().scaledToFill()
                        .frame(width: 56, height: 56).clipShape(.rect(cornerRadius: 10))
                        .overlay(alignment: .topTrailing) {
                            Button {
                                pictures.remove(at: index)
                            } label: {
                                Image(systemName: "xmark.circle.fill").symbolRenderingMode(.palette)
                                    .foregroundStyle(.white, .black.opacity(0.6))
                            }
                            .offset(x: 6, y: -6)
                            .accessibilityLabel("Remove picture")
                        }
                }
            }
            .padding(.top, 6).padding(.horizontal, 2)
        }
    }

    private func add(_ image: UIImage) {
        guard !full, let prepared = PreparedImage(image) else { return }
        pictures.append(prepared)
    }
}
