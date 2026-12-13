import SheprdRemoteCore
import SwiftUI

struct ContinueChat: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let key: PaneKey
    let store: ChatStore
    var closeSession: () -> Void = {}
    @State private var reply: MoveReply?
    @State private var selected: String?
    @State private var choice = 0
    @State private var busy: String?
    @State private var issue: String?
    @State private var confirmingCancel = false
    @State private var pollKey = 0

    private var blocked: Bool {
        guard let chat = store.transcript else { return true }
        return chat.answering || !chat.queued.isEmpty || !store.outgoing.isEmpty || !chat.permissions.isEmpty
    }

    private var target: String {
        model.fleet.machines.first { $0.id == selected }?.computer.name ?? "another computer"
    }

    var body: some View {
        List {
            if let busy {
                ProgressView(busy)
            }
            if let issue {
                Section {
                    Text(issue).foregroundStyle(.secondary)
                    Button("Check status") { run("status") }
                }
            } else if let reply {
                if reply.phase == "done" {
                    Section {
                        Label("This chat is read-only", systemImage: "lock")
                        Text("Your files and original history remain here.")
                        Button("Open chat on \(target)") { openDestination(reply) }
                    }
                } else if reply.running {
                    Section {
                        ProgressView(reply.progress)
                        Text("Keep both computers awake. You can close this sheet and check progress in Session.")
                        if reply.canCancel {
                            Button("Cancel move", role: .destructive) { confirmingCancel = true }
                        }
                    }
                } else if ["uncertain", "interrupted"].contains(reply.phase) {
                    Section {
                        if let error = reply.error { Text(error).foregroundStyle(.secondary) }
                        Text(reply.phase == "uncertain" ? "The destination hasn’t confirmed activation. This chat stays locked." : "The transfer stopped before activation. You can release this chat.")
                        Button(reply.phase == "uncertain" ? "Check activation" : "Release original chat") { run("recover") }
                    }
                } else if let review = reply.review {
                    reviewSections(review)
                } else {
                    if let error = reply.error { Text(error).foregroundStyle(.secondary) }
                    if reply.phase == "cancelled" { Label("Move canceled", systemImage: "checkmark") }
                    picker
                }
            }
        }
        .disabled(busy != nil)
        .navigationTitle("Continue on another computer")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: pollKey) {
            if reply == nil { await request(.init(action: "status", pane: key.pane), label: "Checking chat…") }
            while reply?.running == true, issue == nil, !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                if busy == nil { await request(.init(action: "status", pane: key.pane), label: nil) }
            }
        }
        .confirmationDialog("Cancel this move?", isPresented: $confirmingCancel) {
            Button("Cancel move", role: .destructive) { run("cancel") }
        }
    }

    private var picker: some View {
        Section("Paired computers") {
            if blocked {
                Text("Finish the current turn, approvals and pending sends first.")
            } else {
                ForEach(model.fleet.machines.filter { $0.id != key.device }) { machine in
                    let reason = unavailable(machine.status)
                    Button {
                        choose(machine.id)
                    } label: {
                        LabeledContent(machine.computer.name, value: reason ?? "Review")
                    }
                    .disabled(reason != nil)
                }
                if model.fleet.machines.count < 2 { Text("Pair another computer in Settings first.") }
            }
            Text("Only this chat moves. Both computers need fleet access. Choosing one checks the project without sending your changes.")
                .font(.footnote).foregroundStyle(.secondary)
        }
    }

    private func unavailable(_ status: LinkStatus) -> String? {
        switch status {
        case .online: nil
        case .outdated: "Update Sheprd"
        case .revoked: "Pairing revoked"
        case .connecting: "Connecting"
        default: "Offline"
        }
    }

    @ViewBuilder private func reviewSections(_ review: MoveReply.Review) -> some View {
        let git = review.snapshot
        Section("Destination · \(target)") {
            Text(git.origin)
            Text("\(git.branch) · \(git.head.prefix(8))").font(.caption.monospaced())
            ForEach(review.places.indices, id: \.self) { i in
                let place = review.places[i]
                Button {
                    choice = i
                } label: {
                    HStack {
                        VStack(alignment: .leading) {
                            Text(place.clone ? "Clone into \(place.repository)" : place.repository)
                            Text(place.clone || place.branch == git.branch ? "New worktree · \(place.branch)" : "Branch in use · Create \(place.branch)")
                                .font(.footnote)
                        }
                        Spacer()
                        if choice == i { Image(systemName: "checkmark") }
                    }
                }
            }
            Button("Choose another computer") { selected = nil; reply = nil; issue = nil; resetPicker() }
        }
        Section("Moving · \(review.bytes.formatted()) of 50,000,000 bytes") {
            details("Unpushed commits", git.commits)
            details("Staged", git.staged)
            details("Unstaged", git.unstaged)
            details("New files", git.new_files)
            details("Messages out of \(review.total)", review.messages)
        }
        Section("Staying here") {
            Text("Ignored files, credentials, older messages, attachments, tool logs and other chats. Check the preview for sensitive text. Detection can miss secrets.")
            Text("\(review.agent) starts fresh with the selected conversation and waits for your next message. This chat becomes read-only. Your original files stay here.")
            if blocked { Text("Finish pending sends and approvals first.") }
            if review.places.indices.contains(choice) {
                let clone = review.places[choice].clone
                if clone { Text("The destination uses its own Git credentials. Clone traffic is separate.") }
                Button(clone ? "Clone and move to \(target)" : "Move to \(target)") { run("start", clone: clone) }
                    .buttonStyle(.borderedProminent).disabled(blocked || selected == nil)
            }
        }
    }

    private func details(_ title: String, _ items: [String]) -> some View {
        DisclosureGroup("\(items.count) · \(title)") {
            ForEach(items.indices, id: \.self) { i in Text(verbatim: items[i]).font(.callout) }
        }.disabled(items.isEmpty)
    }

    private func call(_ device: String, _ body: MoveRequest) async throws -> MoveReply {
        try await model.fleet.call(device) { client, token in
            try await client.send("POST", "/api/v2/chat-moves", body: body, bearer: token, timeout: 90)
        }
    }

    private func resetPicker() {
        reply = MoveReply(phase: "available", member: nil, target: nil, job: nil, destination: nil, error: nil, review: nil)
    }

    private func choose(_ device: String) {
        guard busy == nil else { return }
        selected = device
        choice = 0
        busy = "Checking fleet access…"
        issue = nil
        Task {
            defer { busy = nil }
            do {
                let source = try await call(key.device, .init(action: "identity"))
                guard let member = source.member else { issue = source.error; return }
                let grant = try await call(device, .init(action: "grant", source: member))
                guard let job = grant.job, let target = grant.member else { issue = grant.error; return }
                busy = "Checking repository and local changes…"
                reply = try await call(key.device, .init(action: "preview", pane: key.pane, target: target, job: job))
            } catch { issue = "Couldn’t check both computers. Verify the connection and update Sheprd." }
        }
    }

    private func run(_ action: String, clone: Bool? = nil) {
        guard busy == nil else { return }
        busy = action == "cancel" ? "Requesting cancellation…" : "Checking move…"
        let body = MoveRequest(action: action, pane: key.pane, job: reply?.job, choice: choice, clone: clone)
        Task {
            await request(body, label: busy)
            pollKey += 1
        }
    }

    private func request(_ body: MoveRequest, label: String?) async {
        busy = label
        issue = nil
        do {
            let next = try await call(key.device, body)
            guard !Task.isCancelled else { return }
            if next.phase == "review" { resetPicker() } else { reply = next }
        } catch {
            if !Task.isCancelled { issue = "Couldn’t check the move. Reconnect and check status before trying again." }
        }
        if label != nil { busy = nil }
    }

    private func openDestination(_ result: MoveReply) {
        guard let job = result.job, let target = result.target else { return }
        busy = "Finding destination…"
        Task {
            defer { busy = nil }
            for machine in model.fleet.machines where machine.id != key.device {
                guard case .online = machine.status,
                      let identity = try? await call(machine.id, .init(action: "identity")),
                      identity.member == target,
                      let located = try? await call(machine.id, .init(action: "locate", job: job)),
                      located.member == target, let remote = located.destination else { continue }
                dismiss()
                closeSession()
                model.pendingRoute = .chat(PaneKey(device: machine.id, pane: remote), title: machine.computer.name)
                return
            }
            issue = "Reconnect the destination and make sure the moved chat is open there."
        }
    }
}

struct MoveBanner: View {
    let show: () -> Void
    var body: some View {
        BannerCard(symbol: "lock", title: "Read-only chat", message: "Check the move or open the conversation on its new computer.",
                   primary: SurfaceAction(label: "View move", perform: show))
    }
}

struct MoveNotice: View {
    let key: PaneKey
    let store: ChatStore
    @State private var shown = false
    var body: some View {
        MoveBanner { shown = true }
            .padding(.horizontal, 16)
            .sheet(isPresented: $shown) {
                NavigationStack { ContinueChat(key: key, store: store, closeSession: { shown = false }) }
            }
    }
}
