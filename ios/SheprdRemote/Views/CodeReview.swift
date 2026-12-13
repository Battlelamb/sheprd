import SheprdRemoteCore
import SwiftUI
import PhotosUI
import ImageIO
import CoreTransferable
import UniformTypeIdentifiers

/// Per window. Another window on the same pane must never receive this append.
@MainActor @Observable
final class TurnReviewDraft {
    var text = ""
    var photos = 0
    var busy = false
}

/// Bound once to the originating pane. A new conversation in the same pane
/// cannot receive a previous session's comments.
@MainActor @Observable
final class ReviewSession: Identifiable {
    let key: WorkspaceKey
    let pane: PaneKey
    let store: ChatStore
    let draft: TurnReviewDraft
    var canWrite: Bool {
        store.key == pane && store.cursor?.epoch == epoch && store.transcript?.readOnly == false
    }
    /// Recheck after every suspension before dispatch. The host checks this
    /// same epoch under the lock protecting its chat writer.
    func dispatchEpoch(outbox: PhoneOutbox, pin: Fingerprint) throws -> String {
        guard let epoch, canWrite, store.connected, !store.stale, !store.diverged else {
            throw ContextIssue("Reconnect to the original chat before sending this review.")
        }
        guard outbox.canSendContext(pane, pin) else {
            throw ContextIssue("Check the outbox and send earlier messages before sending this review.")
        }
        return epoch.uuidString.lowercased()
    }

    var delivery = "Sending review…"
    let epoch: UUID?
    let title: String
    let agent: String
    let subtitle: String
    var hideTests = false
    var loading = true
    var turns: [ReviewTurn] = []
    var selected: EntryId
    var comments: [ReviewComment] = []
    var sending = false
    var error: String?
    var presented = false
    var preview = false

    init(store: ChatStore, draft: TurnReviewDraft, observer: ChatScreenObserver, workspace: String, selected: EntryId) {
        self.store = store
        self.draft = draft
        key = WorkspaceKey(device: store.key.device, workspace: workspace)
        pane = store.key
        epoch = store.cursor?.epoch
        title = observer.name
        agent = store.transcript?.agent ?? ""
        subtitle = observer.subtitle
        self.selected = selected
    }

    var current: ReviewTurn? { turns.first { $0.id == selected } }
    var isLatest: Bool { turns.first?.id == selected }
    var label: String { label(selected) }
    func label(_ id: EntryId) -> String {
        guard let index = turns.firstIndex(where: { $0.id == id }) else { return "Turn unavailable" }
        return "Turn \(turns.count - index)"
    }

    func count(_ path: String, source: String) -> Int {
        comments.count { $0.path == path && $0.source == source }
    }

    func save(_ note: ReviewComment) -> Bool {
        var next = comments
        if let i = next.firstIndex(where: { $0.id == note.id }) { next[i] = note }
        else { next.append(note) }
        guard ReviewComment.prompt(next) != nil else { return false }
        comments = next
        error = nil
        return true
    }
}

struct ReviewFooter: View {
    let entry: EntryId
    let summary: TurnSummary
    let store: ChatStore
    let open: (EntryId) -> Void
    let point: ResponsePoint?
    let fork: (ResponsePoint) -> Void
    let reveal: () -> Void
    @State private var changes: ChangeList?
    @State private var tools: [Tool] = []

    var body: some View {
        let writable = summary.end == .done && store.transcript?.readOnly == false
        let hasFiles = (changes?.total ?? 0) > 0
        VStack(alignment: .leading, spacing: Tokens.Space.s) {
            if writable && hasFiles {
                ReviewChangesCard(changes: changes) { open(entry) }
            }
            HStack(alignment: .top, spacing: Tokens.Space.s) {
                TurnCompletion(summary: summary, tools: tools,
                               review: writable && !hasFiles ? { open(entry) } : nil, reveal: reveal)
                if writable, let point {
                    Menu {
                        Button("Fork from this response", systemImage: "arrow.triangle.branch") {
                            fork(point)
                        }
                    } label: {
                        Image(systemName: "ellipsis")
                            .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
                    }
                    .accessibilityLabel("Response actions")
                }
            }
        }
        .task(id: entry) {
            guard let entries = store.transcript?.entries else { return }
            let (steps, list) = await Task.detached {
                let steps = ChatTurns.steps(endingAt: entry, in: entries)
                let list = summary.end == .done ? ReviewTurn.history(entries, only: entry).first?.changes : nil
                return (steps, list)
            }.value
            guard !Task.isCancelled else { return }
            tools = steps
            changes = list
        }
    }
}

struct ReviewChangesCard: View {
    let changes: ChangeList?
    let open: () -> Void
    var body: some View {
        Button(action: open) {
            HStack(spacing: Tokens.Space.m) {
                Image(systemName: "doc.on.doc.fill").foregroundStyle(Color.accentColor)
                VStack(alignment: .leading, spacing: Tokens.Space.xxs) {
                    Text("Review changes").font(.headline)
                    if let changes, changes.total > 0 {
                        HStack {
                            Text("\(changes.total) \(changes.total == 1 ? "file" : "files")")
                            Text("+\(changes.files.reduce(0) { $0 + ($1.added ?? 0) })").foregroundStyle(.green)
                            Text("−\(changes.files.reduce(0) { $0 + ($1.removed ?? 0) })").foregroundStyle(.red)
                        }.font(.subheadline.monospacedDigit())
                    }
                }
                Spacer()
                Image(systemName: "chevron.right").foregroundStyle(.secondary)
            }
            .padding(Tokens.Space.xl)
            .background(Color(uiColor: .secondarySystemBackground), in: .rect(cornerRadius: Tokens.Radius.md))
        }.buttonStyle(.plain).accessibilityIdentifier("review-changes")
    }
}

struct ReviewSheet: View {
    @Bindable var session: ReviewSession
    let store: ChatStore
    var body: some View {
        NavigationStack {
            ChangesScreen(key: session.key, review: session)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Close") { session.presented = false }
                    }
                }
        }
        .interactiveDismissDisabled(session.sending)
        .task {
            let entries = store.transcript?.entries ?? []
            let turns = await Task.detached { ReviewTurn.history(entries) }.value
            if !Task.isCancelled {
                session.turns = turns
                session.loading = false
            }
        }
        .sheet(isPresented: $session.preview) {
            NavigationStack {
                ReviewPreview(session: session, store: store)
            }
            .interactiveDismissDisabled(session.sending)
        }
    }
}

struct ReviewButton: View {
    let session: ReviewSession
    var body: some View {
        if !session.comments.isEmpty {
            Button {
                session.preview = true
            } label: {
                Label("Review \(session.comments.count) \(session.comments.count == 1 ? "comment" : "comments")", systemImage: "text.bubble")
                    .frame(maxWidth: .infinity)
            }
            .buttonKind(.prominent).controlSize(.large).padding(.horizontal, Tokens.Space.xl)
            .accessibilityIdentifier("review-comments")
        }
    }
}

struct ReviewEditor: View {
    let session: ReviewSession
    @State var comment: ReviewComment
    var adjust: ((ReviewComment) -> Void)?
    var saved: () -> Void = {}
    @State private var tooLarge = false
    @State private var preparing = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section(comment.path) {
                    ScrollView([.horizontal, .vertical]) {
                        Text(comment.code).font(.system(.footnote, design: .monospaced)).fixedSize()
                    }.defaultScrollAnchor(.topLeading).frame(maxHeight: 140)
                }
                Section {
                    TextField("Comment", text: $comment.text, axis: .vertical)
                        .lineLimit(3...8).accessibilityIdentifier("review-comment")
                        .onChange(of: comment.text) { _, _ in tooLarge = false }
                } footer: {
                    Label("This stays in your review until you send it.", systemImage: "lock")
                }
                ReviewPictures(comment: $comment, session: session, preparing: $preparing)
                if tooLarge { Text("Shorten the review or remove a comment. Limit 32 comments and 128 KB.").foregroundStyle(.red) }
                Button {
                    if session.save(comment) { saved(); dismiss() } else { tooLarge = true }
                } label: {
                    Text(adjust == nil ? "Save changes" : "Add comment").frame(maxWidth: .infinity)
                }
                .buttonKind(.prominent).controlSize(.large).listRowBackground(Color.clear)
                .disabled(preparing || comment.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .navigationTitle(comment.range).navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                if let adjust {
                    ToolbarItem(placement: .primaryAction) { Button("Adjust") { adjust(comment); dismiss() }.disabled(preparing) }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }
}

private struct ReviewPreview: View {
    let session: ReviewSession
    let store: ChatStore
    @Environment(AppModel.self) private var model
    @State private var editing: ReviewComment?

    var body: some View {
        List {
            HStack {
                AgentIcon(agent: session.agent)
                VStack(alignment: .leading) {
                    Text(session.title).font(.headline)
                    Text(session.subtitle).font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Label("Chat only", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
            }.listRowBackground(Color.clear)
            let files = Set(session.comments.map(\.path)).count
            let count = session.comments.count
            Section("\(count) \(count == 1 ? "comment" : "comments") · \(files) \(files == 1 ? "file" : "files")") {
                ForEach(session.comments) { comment in
                    VStack(alignment: .leading, spacing: Tokens.Space.s) {
                        HStack {
                            Text(comment.path).font(.headline)
                            Spacer()
                            Menu("Comment actions", systemImage: "ellipsis") {
                                Button("Edit") { editing = comment }
                                Button("Remove", role: .destructive) { session.comments.removeAll { $0.id == comment.id } }
                            }.labelStyle(.iconOnly)
                        }
                        Text("\(comment.range) · \(comment.source)").font(.caption).foregroundStyle(.secondary)
                        ScrollView(.horizontal) {
                            Text(comment.code).font(.system(.footnote, design: .monospaced)).fixedSize()
                        }.padding(Tokens.Space.s).background(.quaternary, in: .rect(cornerRadius: Tokens.Radius.sm))
                        Text(comment.text)
                        let offset = session.comments.prefix { $0.id != comment.id }.reduce(0) { $0 + $1.images.count }
                        ForEach(comment.images.indices, id: \.self) { i in
                            ReviewThumbnail(bytes: comment.images[i], number: offset + i + 1)
                        }
                    }
                }
            }

        }
        .disabled(session.sending)
        .safeAreaInset(edge: .bottom) {
            VStack(spacing: Tokens.Space.s) {
                if let error = session.error { Text(error).foregroundStyle(.red).accessibilityIdentifier("review-error") }
                if !store.draftPreview.isEmpty || session.draft.photos > 0 {
                    Label("Your draft stays unsent", systemImage: "square.and.pencil").font(.footnote.bold())
                    Text(store.draftPreview).font(.footnote).lineLimit(1).foregroundStyle(.secondary)
                }
                Button(action: send) {
                    if session.sending { ProgressView(session.delivery).frame(maxWidth: .infinity) }
                    else { Label("Send to this chat", systemImage: "arrow.up").frame(maxWidth: .infinity) }
                }.buttonKind(.prominent).controlSize(.large).disabled(session.sending || session.comments.isEmpty)
                Text("One prompt, visible to this chat. Nothing posts to GitHub.").font(.footnote).foregroundStyle(.secondary)
            }.padding(Tokens.Space.xl).background(.bar)
        }
        .navigationTitle("Review comments").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Back") { session.preview = false }.disabled(session.sending)
            }
        }
        .sheet(item: $editing) { ReviewEditor(session: session, comment: $0) }
    }

    private func send() {
        guard !session.sending, let text = ReviewComment.prompt(session.comments) else { return }
        let fleet = model.fleet
        let pane = session.pane
        guard let pin = fleet.machines.first(where: { $0.id == pane.device })?.computer.fingerprint else {
            session.error = "Reconnect to the original computer."
            return
        }
        let images = session.comments.flatMap(\.images)
        session.sending = true
        session.delivery = "Checking review…"
        session.error = nil
        Task {
            defer { session.sending = false }
            @MainActor func checkedEpoch() throws -> String {
                guard let machine = fleet.machines.first(where: { $0.id == pane.device }),
                      machine.computer.fingerprint == pin, case .online = machine.status else {
                    throw ContextIssue("Reconnect to the original computer.")
                }
                return try session.dispatchEpoch(outbox: fleet.outbox, pin: pin)
            }
            var ids: [String] = []
            let epoch: String
            do {
                epoch = try checkedEpoch()
                for (index, jpeg) in images.enumerated() {
                    if index > 0 { _ = try checkedEpoch() }
                    session.delivery = "Uploading image \(index + 1) of \(images.count)…"
                    let id = try await fleet.call(pane.device) { client, token in
                        try await client.upload(jpeg, pane: pane.pane, bearer: token)
                    }
                    ids.append(id)
                }
                session.delivery = "Checking destination…"
                try await fleet.checkDestination(pane, workspace: session.key.workspace, epoch: epoch)
                _ = try checkedEpoch()
            } catch {
                session.error = error.localizedDescription
                return
            }
            session.delivery = "Sending review…"
            if let error = await fleet.send(.prompt(text: text, attachments: ids), to: pane, contextEpoch: epoch) {
                session.error = error
            } else {
                session.comments.removeAll()
                session.preview = false
                session.presented = false
            }
        }
    }
}

/// Downsample the picker file while its temporary URL is valid. Keep only the
/// prepared JPEG in memory. In particular, do not eagerly load a full-size photo.
private struct ReviewPhoto: Transferable {
    let jpeg: Data

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image) { file in
            guard let source = CGImageSourceCreateWithURL(file.file as CFURL, nil),
                  let scaled = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceThumbnailMaxPixelSize: PreparedImage.maxSide
                  ] as CFDictionary),
                  let prepared = PreparedImage(UIImage(cgImage: scaled)) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            return ReviewPhoto(jpeg: prepared.jpeg)
        }
    }
}

private struct ReviewPictures: View {
    @Binding var comment: ReviewComment
    let session: ReviewSession
    @Binding var preparing: Bool
    @State private var choice: PhotosPickerItem?
    @State private var failure: String?

    var body: some View {
        let others = session.comments.filter { $0.id != comment.id }.reduce(0) { $0 + $1.images.count }
        let offset = session.comments.prefix { $0.id != comment.id }.reduce(0) { $0 + $1.images.count }
        Section {
            ForEach(comment.images.indices, id: \.self) { i in
                HStack {
                    ReviewThumbnail(bytes: comment.images[i], number: offset + i + 1)
                    Spacer()
                    Button("Remove", role: .destructive) { comment.images.remove(at: i) }
                        .accessibilityLabel("Remove image \(offset + i + 1)")
                }
            }
            if preparing {
                ProgressView("Preparing image…")
            } else if others + comment.images.count < ReviewComment.imageLimit {
                PhotosPicker(selection: $choice, matching: .images) {
                    Label("Add image", systemImage: "photo.badge.plus")
                }
            } else {
                Text("Four images per review. Remove one to add another.")
            }
            if let failure { Text(failure).foregroundStyle(.red) }
        } footer: {
            Text("Images upload when you send the review.")
        }
        .onChange(of: choice) { _, item in
            guard let item else { return }
            preparing = true
            failure = nil
            Task {
                defer { preparing = false; choice = nil }
                do {
                    guard let photo = try await item.loadTransferable(type: ReviewPhoto.self) else {
                        failure = "Could not prepare this image. Choose another."
                        return
                    }
                    comment.images.append(photo.jpeg)
                } catch {
                    failure = error.localizedDescription
                }
            }
        }
    }
}

private struct ReviewThumbnail: View {
    let bytes: Data
    let number: Int

    var body: some View {
        if let image = UIImage(data: bytes) {
            Image(uiImage: image).resizable().scaledToFit().frame(width: 56, height: 56).accessibilityHidden(true)
        }
        Text("Image \(number) · \(ByteCountFormatter.string(fromByteCount: Int64(bytes.count), countStyle: .file))").font(.footnote)
    }
}
