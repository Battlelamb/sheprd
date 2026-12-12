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

/// The encrypted file covers all pairings. This must work even when
/// there is no readable message to show in the chat or computer list.
struct OutboxRecovery: View {
    let box: PhoneOutbox
    @State private var confirming: OutboxDisk.Unreadable?
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
            if let problem = box.problem {
                Text(problem).font(.footnote).foregroundStyle(Tokens.StatusInk.blocked)
            }
            if busy {
                ProgressView("Checking saved messages…")
            } else {
                HStack {
                    Button("Retry reading") { recover() }.buttonKind(.secondary)
                    if let unreadable = box.unreadable {
                        Button("Discard…", role: .destructive) { confirming = unreadable }
                            .buttonKind(.quiet)
                    }
                }
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.protectedDataDidBecomeAvailableNotification)) { _ in
            if !busy { recover() }
        }
        .alert("Discard saved messages on this phone?", isPresented: Binding(
            get: { confirming != nil }, set: { if !$0 { confirming = nil } }
        ), presenting: confirming) { failure in
            Button("Discard saved messages", role: .destructive) { recover(discarding: failure) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("This permanently removes all saved messages and photos in this phone’s unreadable outbox, across all computers. Delivery may be unknown. Check your chats first. Discarding cannot cancel messages already received.")
        }
    }

    private func recover(discarding failure: OutboxDisk.Unreadable? = nil) {
        guard !busy else { return }
        busy = true
        Task {
            defer { busy = false }
            if let failure { await box.discardUnreadable(failure) }
            else { await box.load() }
        }
    }
}

struct OutboxPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    let store: ChatStore
    let online: Bool
    var recent: UUID?
    @State private var disconnected: Date?
    @State private var countdown: Int?
    @State private var held: UUID?
    @State private var editing: PhonePrompt?
    @State private var removing: PhonePrompt?
    @State private var duplicate: PhonePrompt?
    @State private var expanded = true

    private var box: PhoneOutbox { model.fleet.outbox }
    private var key: PaneKey { store.key }

    var body: some View {
        VStack(spacing: 0) {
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
                                              edit: { held = head.id; countdown = nil; editing = item }, remove: { held = head.id; countdown = nil; removing = item })
                                }
                            }
                            .frame(maxHeight: 168)
                            .scrollBounceBehavior(.basedOnSize)
                        } label: {
                            Label("On this phone · \(rows.count)", systemImage: "iphone")
                                .font(.subheadline.bold())
                        }
                        VStack { controls(rows, head, model.displayName(machine.computer)) }
                            .task(id: candidate(rows)) {
                                guard let id = candidate(rows), let start = disconnected else { return }
                                defer { if held != id { countdown = nil } }
                                for remaining in (1...5).reversed() {
                                    countdown = remaining
                                    do { try await Task.sleep(for: .seconds(1)) } catch { return }
                                    guard !Task.isCancelled, held != id, candidate(rows) == id else { return }
                                }
                                countdown = nil
                                held = id
                                guard Date().timeIntervalSince(start) <= 30 else { return }
                                let shortcuts = model.shortcuts.hints
                                Task {
                                    await box.deliver([head], store: store, fleet: model.fleet, target: head.target,
                                                      shortcuts: shortcuts, automatic: true)
                                }
                            }
                    }
                    .padding(Tokens.Space.l)
                    .background(.quaternary, in: .rect(cornerRadius: Tokens.Radius.md))
                }
                if !box.loaded, box.problem != nil, !LockState.shared.hidesNames {
                    OutboxRecovery(box: box)
                } else if let problem = box.problem {
                    Text(problem).font(.footnote).foregroundStyle(.red)
                }
            }
        }
        .onChange(of: expanded) { _, shown in if !shown { held = recent; countdown = nil } }
        .onChange(of: online) { wasOnline, isOnline in
            if wasOnline && !isOnline {
                held = recent
                disconnected = Date()
            }
        }
        .onChange(of: phase) { _, value in if value != .active { disconnected = nil } }
        .onDisappear { disconnected = nil }
        .task(id: phase) {
            if phase == .active { await box.load() }
        }
        .sheet(item: $editing) { item in
            MessageEditor(saved: item, box: box)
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

    private func candidate(_ rows: [PhonePrompt]) -> UUID? {
        guard let recent, held != recent, let disconnected, phase == .active, online, expanded,
              editing == nil, removing == nil, duplicate == nil, box.progress[key] == nil,
              rows.count == 1, let row = rows.first, row.id == recent,
              !LockState.shared.hidesNames, let chat = store.transcript, let live = store.cursor,
              row.mayResume(chat: chat, live: live, secondsOffline: Date().timeIntervalSince(disconnected))
        else { return nil }
        return recent
    }

    @ViewBuilder private func controls(_ rows: [PhonePrompt], _ head: PhonePrompt, _ name: String) -> some View {
        if let step = box.progress[key] {
            HStack {
                ProgressView(step).font(.footnote)
                if box.uploading.contains(key) {
                    Button("Stop send") { box.stopUpload(key) }.buttonKind(.secondary)
                }
            }
        } else if let countdown, candidate(rows) != nil {
            HStack {
                Text("Sending to \(name) in \(countdown)s").font(.footnote)
                Spacer()
                Button("Hold") { held = head.id; self.countdown = nil }.buttonKind(.secondary)
            }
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
