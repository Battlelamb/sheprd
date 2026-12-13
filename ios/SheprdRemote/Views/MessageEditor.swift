import PhotosUI
import SheprdRemoteCore
import SwiftUI

/// A private working copy. The shared composer and its uploads never change.
@MainActor @Observable
final class QueueEdit: Identifiable {
    let queued: Queued?
    var text: String
    var keep: [Int]
    var pictures: [Data]
    var unconfirmed = false

    init(queued: Queued) {
        self.queued = queued
        text = queued.text
        keep = Array(queued.attachments.indices)
        pictures = []
    }

    init(saved: PhonePrompt) {
        queued = nil
        text = saved.text
        pictures = saved.pictures
        keep = []
    }

    var valid: Bool {
        let words = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return !words.hasPrefix("/") && (!words.isEmpty || !pictures.isEmpty || !keep.isEmpty) && Draft.fits(text)
    }

    func matches(_ live: [Queued]) -> Bool {
        guard let queued, let token = queued.editToken else { return false }
        return live.contains { $0.id == queued.id && $0.editToken == token && !$0.steered }
    }
}

struct MessageEditor: View {
    private enum Destination {
        case sample
        case saved(PhonePrompt, PhoneOutbox)
        case computer(ChatStore, Fleet, () -> Void)
    }

    @Environment(\.dismiss) private var dismiss
    @State private var edit: QueueEdit
    private let destination: Destination
    @State private var step: String?
    @State private var problem: String?
    @State private var pick: PhotosPickerItem?
    @State private var replace: Int?
    @State private var choosing = false

    #if DEBUG
    init(sample: QueueEdit) {
        destination = .sample
        _edit = State(initialValue: sample)
    }
    #endif

    init(saved: PhonePrompt, box: PhoneOutbox) {
        destination = .saved(saved, box)
        _edit = State(initialValue: QueueEdit(saved: saved))
    }

    init(edit: QueueEdit, store: ChatStore, fleet: Fleet, retain: @escaping () -> Void) {
        destination = .computer(store, fleet, retain)
        _edit = State(initialValue: edit)
    }

    private var review: Bool {
        guard case let .computer(store, _, _) = destination else { return false }
        return edit.unconfirmed || (store.connected && !store.stale && !edit.matches(store.transcript?.queued ?? []))
    }

    private var available: Bool {
        guard case let .computer(store, _, _) = destination else { return true }
        return store.connected && !store.stale && store.transcript?.readOnly == false
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Message", text: $edit.text, axis: .vertical)
                    attachments
                } footer: {
                    if review {
                        Text("The original changed or may have started. Keep this edit until you leave the chat, separate from your draft.")
                    } else if !available {
                        Text("Reconnect to save this edit.")
                    } else if edit.queued == nil {
                        Text("Review before sending from this phone.")
                    } else {
                        Text("Keeps its place. The original can start while you edit.")
                    }
                }
                if let step { ProgressView(step) }
                if let problem { Text(problem).foregroundStyle(Tokens.StatusInk.blocked) }
                if review, case let .computer(_, _, retain) = destination {
                    Button("Keep for review") { retain(); dismiss() }
                }
            }
            .navigationTitle(edit.queued == nil ? "Edit saved message" : "Edit queued message")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(review ? "Discard edit" : "Cancel") { dismiss() }.disabled(step != nil)
                }
                if !review {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Save") {
                            step = "Saving…"
                            Task { await save() }
                        }.disabled(step != nil || !available || !edit.valid)
                    }
                }
            }
            .disabled(step != nil)
        }
        .interactiveDismissDisabled(step != nil || review)
        .photosPicker(isPresented: $choosing, selection: $pick, matching: .images)
        .onChange(of: pick) { _, value in
            guard let value else { return }
            pick = nil
            step = "Preparing photo…"
            Task {
                defer { step = nil }
                guard let data = try? await value.loadTransferable(type: Data.self),
                      let jpeg = await Self.prepare(data) else {
                    problem = "Couldn’t prepare this photo. Try a different image."
                    return
                }
                problem = nil
                if let replace, edit.pictures.indices.contains(replace) { edit.pictures[replace] = jpeg }
                else if edit.keep.count + edit.pictures.count < 4 { edit.pictures.append(jpeg) }
            }
        }
    }

    @concurrent private static func prepare(_ data: Data) async -> Data? {
        guard let image = UIImage(data: data) else { return nil }
        return PreparedImage(image)?.jpeg
    }

    @ViewBuilder private var attachments: some View {
        if let row = edit.queued {
            ForEach(edit.keep, id: \.self) { index in
                HStack {
                    VStack(alignment: .leading) {
                        Text(URL(fileURLWithPath: row.attachments[index].path).lastPathComponent).lineLimit(2)
                        Text("On computer").font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Remove", role: .destructive) { edit.keep.removeAll { $0 == index } }
                }
            }
        }
        ForEach(edit.pictures.indices, id: \.self) { index in
            HStack {
                if let image = UIImage(data: edit.pictures[index]) {
                    Image(uiImage: image).resizable().scaledToFit().frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
                }
                Button("Replace") { replace = index; choosing = true }
                Spacer()
                Button("Remove", role: .destructive) { edit.pictures.remove(at: index) }
            }
            .buttonStyle(.borderless)
        }
        if edit.keep.count + edit.pictures.count < 4 && !review {
            Button { replace = nil; choosing = true } label: { Label("Add photo", systemImage: "plus") }
        }
    }

    private func save() async {
        defer { step = nil }
        problem = nil
        switch destination {
        case .sample: break
        case let .saved(original, box):
            var changed = original
            changed.text = edit.text
            changed.pictures = edit.pictures
            guard await box.update(changed) else {
                problem = box.problem ?? "The saved message changed. Review the outbox."
                return
            }
        case let .computer(store, fleet, _):
            let key = store.key
            guard let row = edit.queued, let token = row.editToken,
                  let pin = fleet.machines.first(where: { $0.id == key.device })?.computer.fingerprint else {
                problem = "Computer unavailable. Reopen this chat."
                return
            }
            var uploads: [String] = []
            do {
                for photo in edit.pictures {
                    step = "Uploading photo \(uploads.count + 1) of \(edit.pictures.count)…"
                    let handle = try await fleet.call(key.device) { client, bearer in
                        guard client.fingerprint == pin else { throw CancellationError() }
                        return try await client.upload(photo, pane: key.pane, bearer: bearer)
                    }
                    uploads.append(handle)
                }
            } catch {
                problem = "Upload failed. Check the connection and photos."
                return
            }
            guard available, !review else { return }
            step = "Saving on computer…"
            let command = ChatCommand.editQueued(id: row.id, token: token, text: edit.text, keep: edit.keep, uploads: uploads)
            do {
                problem = try await fleet.call(key.device) { client, bearer in
                    guard client.fingerprint == pin else { throw CancellationError() }
                    return try await client.command(command, pane: key.pane, bearer: bearer)
                }
                if problem != nil { return }
            } catch RemoteError.status(400, let reason) {
                problem = reason
                return
            } catch {
                edit.unconfirmed = true
                problem = "Save unconfirmed. Check the queue before editing again."
                return
            }
        }
        dismiss()
    }
}
