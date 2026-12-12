import PhotosUI
import SwiftUI

/// A new workspace's first prompt, in the chat's own composer pinned below
/// the form: pictures from the + menu or pasted into the field, dictation,
/// and the arrow that creates the workspace. The pictures are kept here and
/// uploaded on Create, to whichever computer is chosen then.
struct FirstPromptComposer: View {
    /// As many as the chat composer takes.
    static let limit = 4

    @Binding var prompt: String
    @Binding var pictures: [PreparedImage]
    /// Whether the form holds what Create needs.
    let ready: Bool
    let create: () -> Void

    @State private var focused = false
    @State private var picks: [PhotosPickerItem] = []
    @State private var choosing = false
    @State private var taking = false
    @State private var clipboardHasImage = UIPasteboard.general.hasImages
    @State private var dictation = Dictation()
    /// What was typed before dictating, which the words follow.
    @State private var beforeDictation = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !pictures.isEmpty { pictureStrip }
            if case let .failed(reason) = dictation.phase {
                Text(reason).font(.footnote).foregroundStyle(.secondary).padding(.horizontal, 4)
            }
            // One capsule, as the chat's: + at its start, then the text,
            // then dictation or the arrow at its end.
            HStack(alignment: .bottom, spacing: 2) {
                StableMenu(
                    systemImage: "plus",
                    accessibilityLabel: "Add a picture",
                    look: .inline(side: Tokens.Size.tapTargetIOS),
                    entries: entries
                )
                ComposerField(placeholder: "First prompt…", text: $prompt, focused: $focused) { images in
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
            guard dictation.active || !words.isEmpty else { return }
            prompt = beforeDictation.isEmpty ? words : beforeDictation + " " + words
        }
        .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)) { _ in
            clipboardHasImage = UIPasteboard.general.hasImages
        }
        .onDisappear { Task { await dictation.stop() } }
    }

    private var full: Bool { pictures.count >= Self.limit }

    private var entries: [MenuEntry] {
        var entries: [MenuEntry] = []
        if clipboardHasImage {
            entries.append(.button("Paste Photo", systemImage: "doc.on.clipboard", isDisabled: full) {
                for image in UIPasteboard.general.images ?? [] { add(image) }
            })
        }
        entries.append(.button("Photo Library", systemImage: "photo.on.rectangle", isDisabled: full) { choosing = true })
        if UIImagePickerController.isSourceTypeAvailable(.camera) {
            entries.append(.button("Take Photo", systemImage: "camera", isDisabled: full) { taking = true })
        }
        return entries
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
