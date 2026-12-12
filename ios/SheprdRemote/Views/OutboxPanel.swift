import SheprdRemoteCore
import SwiftUI

struct OutboxRow: View {
    let number: Int
    let text: String
    let pictures: Int
    let locked: Bool
    let edit: () -> Void
    let remove: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
            HStack(alignment: .firstTextBaseline) {
                Text(String(number)).font(.caption.bold()).foregroundStyle(.secondary)
                Text(text).lineLimit(3).frame(maxWidth: .infinity, alignment: .leading)
            }
            if pictures > 0 {
                Label("\(pictures) attached", systemImage: "photo").font(.caption)
            }
            if !locked {
                HStack {
                    Spacer()
                    Button("Edit", action: edit).buttonKind(.quiet).frame(minHeight: Tokens.Size.tapTargetIOS)
                    Button("Remove", role: .destructive, action: remove).buttonKind(.quiet).foregroundStyle(Tokens.StatusInk.blocked)
                }
            }
        }
    }
}

struct OutboxPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    let store: ChatStore
    let online: Bool
    @State private var editing: PhonePrompt?
    @State private var removing: PhonePrompt?
    @State private var duplicate: PhonePrompt?
    @State private var expanded = true

    private var box: PhoneOutbox { model.fleet.outbox }
    private var key: PaneKey { store.key }

    var body: some View {
        Group {
            if let machine = model.fleet.machines.first(where: { $0.id == key.device }) {
                let rows = box.items(key, machine.computer.fingerprint)
                if let head = rows.first, !LockState.shared.hidesNames {
                    VStack(alignment: .leading, spacing: Tokens.Space.xs) {
                        DisclosureGroup(isExpanded: $expanded) {
                            ScrollView {
                                ForEach(Array(rows.enumerated()), id: \.element.id) { offset, item in
                                    Divider()
                                    OutboxRow(number: offset + 1, text: item.text, pictures: item.pictures.count,
                                              locked: item.uncertain || box.progress[key] != nil,
                                              edit: { editing = item }, remove: { removing = item })
                                }
                            }
                            .frame(maxHeight: 168)
                            .scrollBounceBehavior(.basedOnSize)
                        } label: {
                            Label("On this phone · \(rows.count)", systemImage: "iphone")
                                .font(.subheadline.bold())
                        }
                        controls(rows, head, model.displayName(machine.computer))
                    }
                    .padding(Tokens.Space.l)
                    .background(.quaternary, in: .rect(cornerRadius: Tokens.Radius.md))
                }
                if let problem = box.problem {
                    Text(problem).font(.footnote).foregroundStyle(.red)
                }
            }
        }
        .task(id: phase) {
            if phase == .active { await box.load() }
        }
        .sheet(item: $editing) { item in
            EditOutboxPrompt(item: item) { edited in
                Task { await box.update(edited) }
            }
        }
        .alert("Remove the copy on this phone?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { item in
            Button("Remove", role: .destructive) { Task { await box.update(item, remove: true) } }
            Button("Cancel", role: .cancel) {}
        } message: { item in
            Text(item.uncertain ? "The computer may still run it. Removing the local copy cannot cancel it." : item.text)
        }
        .alert("Risk sending twice?", isPresented: Binding(get: { duplicate != nil }, set: { if !$0 { duplicate = nil } }), presenting: duplicate) { item in
            Button("Prepare another copy", role: .destructive) { Task { await box.update(item, duplicate: true) } }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("The first message might already be running. Check the chat first.") }
    }

    @ViewBuilder private func controls(_ rows: [PhonePrompt], _ head: PhonePrompt, _ name: String) -> some View {
        if let step = box.progress[key] {
            ProgressView(step).font(.footnote)
        } else if head.uncertain {
            Text("Delivery unknown. The next message will wait.").font(.footnote)
            HStack {
                Button("Check delivery") {
                    Task { await box.deliver([head], store: store, fleet: model.fleet, target: head.target, shortcuts: [], check: true) }
                }.buttonKind(.secondary)
                Menu("More") {
                    Button("Forget local copy", role: .destructive) { removing = head }
                    Button("Send another copy…") { duplicate = head }
                }
            }
        } else if !online {
            Text("Waiting for \(name). Saved for up to 7 days.").font(.footnote)
        } else if let chat = store.transcript, let cursor = store.cursor {
            let target = PhonePrompt.Target(chat, cursor)
            let batch = Array(rows.prefix { $0.target == head.target && !$0.uncertain })
            if head.target.epoch != cursor.epoch || head.refusal == "gone" {
                Text("The original chat is gone or was replaced. These messages stay here.")
            } else if !chat.promptDelivery || head.refusal == "unsupported" {
                Text("Update the computer and chat to deliver saved messages.")
            } else if chat.auth != nil || !chat.permissions.isEmpty || chat.readOnly {
                Text("Resolve the live request before sending.")
            } else {
                if let reason = head.refusal { Text("Not sent · \(reason.replacingOccurrences(of: "_", with: " "))").font(.footnote) }
                if head.target != target { Text("Changed from \(head.target.label) to \(target.label)").font(.footnote.bold()) }
                if head.stale { Text("Saved over 24 hours ago. Review before sending.").font(.footnote) }
                Button("\(head.refusal == nil ? "Send" : "Retry") \(batch.count) to \(name) · \(target.agent)") {
                    Task { await box.deliver(batch, store: store, fleet: model.fleet, target: target, shortcuts: model.shortcuts.hints) }
                }.buttonKind(.prominent)
            }
        }
    }
}

private struct EditOutboxPrompt: View {
    @Environment(\.dismiss) private var dismiss
    @State var item: PhonePrompt
    let save: (PhonePrompt) -> Void

    var body: some View {
        NavigationStack {
            Form {
                TextField("Message", text: $item.text, axis: .vertical)
                if !item.pictures.isEmpty {
                    ForEach(item.pictures.indices, id: \.self) { i in
                        HStack {
                            if let image = UIImage(data: item.pictures[i]) {
                                Image(uiImage: image).resizable().scaledToFit().frame(width: 56, height: 56)
                            }
                            Button("Remove photo", role: .destructive) { item.pictures.remove(at: i) }
                        }
                    }
                }
            }
            .navigationTitle("Edit saved message")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    let words = item.text.trimmingCharacters(in: .whitespacesAndNewlines)
                    Button("Save") { save(item); dismiss() }
                        .disabled(words.hasPrefix("/") || (words.isEmpty && item.pictures.isEmpty) || !Draft.fits(item.text))
                }
            }
        }
    }
}
