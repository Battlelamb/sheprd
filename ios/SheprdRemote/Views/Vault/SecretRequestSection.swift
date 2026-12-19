import SheprdRemoteCore
import SwiftUI

extension EnvironmentValues {
    /// The chat a transcript row belongs to, so a `:::secret` card can ask
    /// that chat's computer for its pending request. `nil` outside a chat.
    @Entry var chatPane: PaneKey?
}

/// The body of a `:::secret` card (`docs/mobile-secret-vault-plan.md`,
/// Answering an agent): the computer, worktree, key, and destination as the
/// daemon parsed them, the agent's reason quoted below as untrusted text,
/// and the ways to answer, then the computer's receipt.
struct SecretRequestSection: View {
    let key: String
    let dest: String
    /// Whether the computer still lists the command's request; checked
    /// again once it does not, so one answered elsewhere closes here.
    let asked: Bool
    @Environment(AppModel.self) private var app
    @Environment(\.chatPane) private var pane
    @State private var model: SecretRequestModel
    @State private var entering = false
    @State private var choosing = false

    init(key: String, dest: String, requestID: String? = nil, asked: Bool = true) {
        self.key = key
        self.dest = dest
        self.asked = asked
        _model = State(initialValue: SecretRequestModel(key: key, dest: dest, requestID: requestID))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let pane {
                content(pane)
                    // Fetched again each time the computer comes online, or
                    // the command's request closes.
                    .task(id: [online(pane), asked]) { await model.refresh(pane: pane, app: app) }
                    .sheet(isPresented: $entering) {
                        if case let .found(request) = model.lookup {
                            NavigationStack {
                                SecretEntrySheet(request: request, canSave: canSave(request)) { value, save in
                                    model.enterOnce(value, save: save, pane: pane, app: app)
                                }
                            }
                        }
                    }
                    .sheet(isPresented: $choosing) {
                        if case let .found(request) = model.lookup {
                            NavigationStack {
                                VaultChooseSheet(request: request, device: pane.device, entries: openable) { entry in
                                    model.fill(from: entry, pane: pane, app: app)
                                }
                            }
                        }
                    }
            } else {
                caption("\(key) → \(dest)")
            }
        }
        .task { if app.vault.phase == .loading { await app.vault.load() } }
        // A value kept for "Write anyway" or "Try Again" lives no longer
        // than the card on screen.
        .onDisappear { model.forget() }
    }

    private func online(_ pane: PaneKey) -> Bool {
        if case .online = app.fleet.status(of: pane.device) { true } else { false }
    }

    @ViewBuilder
    private func content(_ pane: PaneKey) -> some View {
        switch model.answer.step {
        case .written:
            // The request is gone once written: show the receipt, not "Answered".
            if case let .found(request) = model.lookup { details(request) }
            status(pane)
        default:
            switch model.lookup {
            case .loading:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    caption(String(localized: "Finding the request on \(app.computers.displayName(forDevice: pane.device) ?? String(localized: "the computer"))…"))
                }
            case let .found(request):
                details(request)
                actions(request, pane: pane)
                status(pane)
            case .answered:
                caption("\(key) → \(dest)")
                Label("Answered", systemImage: "checkmark.circle.fill")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
            case .unsupported:
                Label("This computer can't take secrets from the phone yet; update Sheprd there.", systemImage: "arrow.down.circle")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            case let .offline(name):
                Label("\(name) is offline. The request shows here once it is connected.", systemImage: "wifi.slash")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            case let .failed(message):
                Text(verbatim: message).font(.caption.weight(.medium)).foregroundStyle(.red)
                Button("Try Again") { Task { await model.refresh(pane: pane, app: app) } }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            }
        }
    }

    /// What the daemon parsed; then the agent's own words, quoted.
    private func details(_ request: VaultRequest) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            row("Computer", request.computer)
            if let worktree = request.worktree { row("Worktree", worktree) }
            row("Key", request.key)
            row("Destination", request.dest)
            if !request.reason.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    Text("The agent says").font(.caption2).foregroundStyle(.secondary)
                    Text(verbatim: "“\(request.reason)”")
                        .font(.caption.italic())
                        .foregroundStyle(.secondary)
                        .lineLimit(6)
                        .padding(.leading, 8)
                        .overlay(alignment: .leading) { Rectangle().fill(.quaternary).frame(width: 2) }
                }
                .padding(.top, 2)
            }
        }
    }

    private func row(_ label: LocalizedStringKey, _ value: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(label).font(.caption).foregroundStyle(.secondary).frame(width: 82, alignment: .leading)
            Text(verbatim: value).font(.caption.monospaced()).lineLimit(2).truncationMode(.middle).textSelection(.enabled)
        }
    }

    /// The vault's entries when its values can be opened; none otherwise,
    /// so only "Enter once" shows.
    private var openable: [VaultEntry] {
        app.vault.phase == .ready && app.vault.biometry == .available ? app.vault.entries.filter { $0.canSend } : []
    }

    private func canSave(_ request: VaultRequest) -> Bool {
        app.vault.phase == .ready && app.vault.biometry == .available
            && app.vault.vault.isNameFree(request.key) && app.vault.vault.entries.count < VaultRules.maxEntries
    }

    @ViewBuilder
    private func actions(_ request: VaultRequest, pane: PaneKey) -> some View {
        let busy = model.answer.pending
        if let match = VaultMatch.entry(in: openable, for: request, device: pane.device) {
            Button {
                model.fill(from: match, pane: pane, app: app)
            } label: {
                Label("Fill from vault (\(match.name))", systemImage: "lock.open.fill")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .tint(.purple)
            .controlSize(.small)
            .disabled(busy)
        } else {
            HStack(spacing: 8) {
                if !openable.isEmpty {
                    Button("Choose from vault…") { choosing = true }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .disabled(busy)
                }
                Button("Enter once") { entering = true }
                    .buttonStyle(.borderedProminent)
                    .tint(.purple)
                    .controlSize(.small)
                    .disabled(busy)
            }
        }
    }

    @ViewBuilder
    private func status(_ pane: PaneKey) -> some View {
        switch model.answer.step {
        case .idle:
            EmptyView()
        case let .unlocking(name):
            progress(String(localized: "Waiting for \(VaultKeys.biometryName) to open \(name)…"))
        case let .sending(computer):
            progress(String(localized: "Sending to \(computer)…"))
        case let .written(dest):
            Label(VaultDestination.written(dest), systemImage: "checkmark.circle.fill")
                .font(.caption.weight(.medium))
                .foregroundStyle(.green)
        case let .refused(reason, dest):
            Text(verbatim: reason.words(dest: dest)).font(.caption.weight(.medium)).foregroundStyle(.red)
            if model.canWriteAnyway {
                Button("Write anyway") { model.resend(allowTracked: true, pane: pane, app: app) }
                    .buttonStyle(.bordered)
                    .tint(.orange)
                    .controlSize(.small)
            }
        case let .failed(message):
            Text(verbatim: message).font(.caption.weight(.medium)).foregroundStyle(.red)
            if model.canRetry {
                Button("Try Again") { model.resend(allowTracked: false, pane: pane, app: app) }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            }
        }
        if let note = model.saveNote {
            Text(verbatim: note).font(.caption).foregroundStyle(.secondary)
        }
    }

    private func progress(_ text: String) -> some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            caption(text)
        }
    }

    private func caption(_ text: String) -> some View {
        Text(verbatim: text).font(.caption).foregroundStyle(.secondary)
    }
}
