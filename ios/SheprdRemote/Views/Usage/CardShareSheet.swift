import SheprdRemoteCore
import SwiftUI
import UniformTypeIdentifiers

/// What a share card draws, once its summary is read: the summary's JSON,
/// which names the card, and the post's text.
struct CardContent: Equatable {
    let body: Data
    let text: String

    /// The content of `summary`, with `text` written from it.
    init?<Summary: Encodable>(_ summary: Summary?, text: (Summary) -> String) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        guard let summary, let body = try? encoder.encode(summary) else { return nil }
        self.body = body
        self.text = text(summary)
    }
}

/// Picks a design for a share card, then shares the card with its post text
/// through the system share sheet, so X gets the image attached. Opens at
/// once with placeholders; the summary and each card are read as needed. A
/// tap on Share before they are read shows progress at once, and the share
/// sheet opens once both are there.
struct CardShareSheet<Design: ShareCardDesign>: View {
    let store: ShareCardStore<Design>
    /// Who draws the card and of what, for the store.
    let source: String
    /// What the card draws; nil until the summary is read.
    let content: CardContent?
    /// Whether the summary is being read.
    let readingSummary: Bool
    /// Why the summary could not be read.
    let summaryFailure: String?
    /// What the line over the button says while the summary is read.
    let readingNote: String
    /// Reads the summary again.
    let reload: () async -> Void
    let fetch: ShareCardStore<Design>.Fetch
    typealias MakeVideo = @MainActor (@MainActor @Sendable (String) -> Void) async throws -> URL
    let makeVideo: MakeVideo?
    let previewFrame: (@MainActor (Int) async throws -> Data)?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var animated: UIImage?

    @Environment(\.dismiss) private var dismiss
    /// The design last shared, picked first next time.
    @AppStorage private var stored: String
    @State private var selection: Design = .preferred
    @State private var anchor = ShareAnchor()
    /// Share was tapped before the summary or the card was read.
    @State private var waiting = false
    @State private var saving = false
    @State private var videoTask: Task<Void, Never>?
    @State private var feedback: String?

    init(
        store: ShareCardStore<Design>,
        source: String,
        content: CardContent?,
        readingSummary: Bool,
        summaryFailure: String?,
        readingNote: String,
        designKey: String,
        reload: @escaping () async -> Void,
        previewFrame: (@MainActor (Int) async throws -> Data)? = nil,
        makeVideo: MakeVideo? = nil,
        fetch: @escaping ShareCardStore<Design>.Fetch
    ) {
        self.store = store
        self.source = source
        self.content = content
        self.readingSummary = readingSummary
        self.summaryFailure = summaryFailure
        self.readingNote = readingNote
        self.reload = reload
        self.makeVideo = makeVideo
        self.previewFrame = previewFrame
        self.fetch = fetch
        _stored = AppStorage(wrappedValue: Design.preferred.rawValue, designKey)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                CardDesignPicker(
                    selection: $selection,
                    phase: { design in
                        let phase = store.phase(key(design), body: content?.body)
                        if design.isVideo, design == selection, let animated, case let .ready(_, png) = phase {
                            return .ready(animated, png: png)
                        }
                        return phase
                    },
                    preparing: waiting,
                    note: note,
                    copyImage: copyImage,
                    saveImage: saveImage,
                    saving: saving,
                    share: share
                )
                .padding(.vertical, Tokens.Space.l)
            }
            .scrollBounceBehavior(.basedOnSize)
            .background(ShareAnchorView(anchor: anchor))
            .navigationTitle("Share on X")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close", systemImage: "xmark") { dismiss() }
                }
            }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .onAppear { selection = Design.stored(stored) }
        .onDisappear { videoTask?.cancel() }
        .onChange(of: selection) {
            animated = nil
            feedback = nil
        }
        .onChange(of: reduceMotion) { animated = nil }
        // The summary can arrive after the grid appears. Render the last pick
        // first, then each remaining thumbnail from the same snapshot.
        .task(id: content?.body) {
            guard let content else { return }
            let first = selection
            await store.load(key(first), body: content.body, fetch: fetch)
            for design in Design.allCases where design != first {
                guard !Task.isCancelled else { return }
                await store.load(key(design), body: content.body, fetch: fetch)
            }
        }
        .task(id: selection.isVideo && ready && !reduceMotion) {
            guard selection.isVideo, ready, !reduceMotion, let previewFrame else { return }
            defer { if !Task.isCancelled { animated = nil } }
            for index in stride(from: 0, to: 48, by: 2) {
                let deadline = ContinuousClock.now.advanced(by: .milliseconds(125))
                guard !saving, !waiting, let data = try? await previewFrame(index), !Task.isCancelled else { return }
                animated = UIImage(data: data)
                try? await Task.sleep(until: deadline, clock: .continuous)
            }
        }
        .onChange(of: ready) { _, ready in
            if ready, waiting { present() }
        }
        .onChange(of: failure) { _, failure in
            if waiting, let failure {
                waiting = false
                feedback = failure
            }
        }
        .onChange(of: reading) { _, reading in
            if !reading { settle() }
        }
    }

    private func key(_ design: Design) -> ShareCardStore<Design>.Key {
        ShareCardStore<Design>.Key(source: source, design: design)
    }

    /// The line over the button: an error, else what is still read.
    private var note: String? {
        if let feedback { return feedback }
        if content == nil, let summaryFailure { return summaryFailure }
        if waiting, content == nil { return readingNote }
        return nil
    }

    /// Whether the post can go: the summary and the picked card are read.
    private var ready: Bool {
        content != nil && store.phase(key(selection), body: content?.body).image != nil
    }

    /// Why the post cannot go, once reading the summary or card failed.
    private var failure: String? {
        switch store.phase(key(selection), body: content?.body) {
        case let .failed(reason), let .unavailable(reason): return reason
        default: return content == nil ? summaryFailure : nil
        }
    }

    /// Whether the summary or the picked card is still being read.
    private var reading: Bool {
        readingSummary || store.isLoading(key(selection))
    }

    /// Ends a wait once nothing is read any more: presents the sheet, or
    /// shows why it cannot open. A retry that fails as before changes
    /// neither `ready` nor `failure`, so this runs when the reads end.
    private func settle() {
        guard waiting, !reading else { return }
        if ready {
            present()
            return
        }
        waiting = false
        feedback = failure ?? "Could not prepare the card. Try again."
    }

    private var selectedPNG: Data? {
        guard case let .ready(_, png) = store.phase(key(selection), body: content?.body) else { return nil }
        return png
    }

    private func copyImage() {
        guard let png = selectedPNG else { return }
        UIPasteboard.general.setData(png, forPasteboardType: UTType.png.identifier)
        feedback = "Image copied"
    }

    private func saveImage() {
        if selection.isVideo {
            exportVideo(save: true)
            return
        }
        guard !saving, let png = selectedPNG else { return }
        saving = true
        feedback = nil
        Task {
            defer { saving = false }
            do {
                try await LibrarySaver.saveImageToPhotos(png)
                feedback = "Saved to Photos"
            } catch {
                feedback = error.localizedDescription
            }
        }
    }

    private func exportVideo(save: Bool) {
        guard !saving, let makeVideo, let content else { return }
        saving = true
        feedback = "Preparing Replay…"
        videoTask = Task {
            defer {
                saving = false
                videoTask = nil
            }
            do {
                let url = try await makeVideo { feedback = $0 }
                var handedOff = false
                defer { if !handedOff { try? FileManager.default.removeItem(at: url) } }
                try Task.checkCancellation()
                if save {
                    feedback = "Saving to Photos…"
                    try await LibrarySaver.saveToPhotos(url, video: true)
                    feedback = "Saved to Photos"
                } else {
                    feedback = nil
                    anchor.present(items: [url, content.text], temporaryFile: url) { dismiss() }
                    handedOff = true
                }
            } catch is CancellationError {
                feedback = nil
            } catch {
                feedback = error.localizedDescription
            }
        }
    }

    private func share() {
        feedback = nil
        stored = selection.rawValue
        if ready {
            present()
            return
        }
        waiting = true
        // Reads again whatever failed or is missing; anything under way
        // carries on. Each read flips `reading`, so `settle` presents the
        // sheet or says why not once the reads end, from the view as it is
        // then rather than as this tap saw it.
        if let body = content?.body {
            let picked = key(selection)
            Task { await store.load(picked, body: body, fetch: fetch) }
        } else if !readingSummary {
            Task { await reload() }
        }
    }

    private func present() {
        waiting = false
        guard let content, let image = store.phase(key(selection), body: content.body).image else { return }
        if selection.isVideo {
            exportVideo(save: false)
            return
        }
        anchor.present(items: [ShareCardItem(image: image), content.text]) {
            dismiss()
        }
    }
}
