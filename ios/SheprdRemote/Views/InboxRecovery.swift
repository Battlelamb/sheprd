import SheprdRemoteCore
import SwiftUI

struct InboxRecovery: View {
    @Environment(AppModel.self) private var model
    let key: PaneKey
    @State private var confirm: ChatInbox?
    @State private var pending: ChatInbox.Action?
    @State private var failure: String?
    @State private var limits = false

    var body: some View {
        if let item = model.fleet.chatItems.first(where: { $0.key == key }),
           let state = item.chat.summary?.inbox, state.limited || state.folder != .active {
            TimelineView(.periodic(from: .now, by: 30)) { tick in
                let reset = state.resetMs.map { Date(timeIntervalSince1970: Double($0) / 1000) }
                let host = item.computer.name
                let future = (reset ?? .distantPast) > tick.date
                let deferred = state.folder != .active
                let title = state.scheduled ? "Resume scheduled" : deferred ? state.folder.rawValue
                    : state.expired ? "Resume skipped" : state.changed ? "Reset time changed" : "Usage limit reached"
                let detail = state.untilMs.map { "Back " + Date(timeIntervalSince1970: Double($0) / 1000).formatted() }
                    ?? (state.settled ? "Reopen to return to Home." : reset.map { "\(host) · \($0.formatted()) \(TimeZone.current.abbreviation() ?? "")" } ?? "Reset time unknown. Retry manually.")
                BannerCard(symbol: "clock", title: title,
                    message: pending != nil ? "Waiting for \(host)…" : [detail, failure].compactMap { $0 }.joined(separator: "\n"),
                    primary: primary(state, future: future),
                    secondary: !deferred && !state.scheduled && future ?
                        SurfaceAction(label: "Snooze until reset") { submit(.untilReset, state) } : nil)
                    .disabled(pending != nil)
            }
            .onChange(of: state) { _, _ in
                confirm = nil
                failure = nil
            }
            .confirmationDialog("Continue once on \(item.computer.name)?", isPresented: Binding(
                get: { confirm != nil }, set: { if !$0 { confirm = nil } }
            ), presenting: confirm) { snapshot in
                Button("Resume at reset") { submit(.resume, snapshot) }
            } message: { snapshot in
                Text("At \(Date(timeIntervalSince1970: Double(snapshot.resetMs ?? 0) / 1000).formatted()), the computer will ask this agent to continue the interrupted task once, even if this phone is offline. New input received there cancels it.")
            }
            .sheet(isPresented: $limits) {
                NavigationStack {
                    ProvidersLimitsList { EmptyView() }
                        .navigationTitle("Usage limits")
                        .toolbar { Button("Done") { limits = false } }
                        .task { await ProviderUsageCache.shared.loadAll(model: model, forceRefresh: true) }
                }
            }
        }
    }

    private func primary(_ state: ChatInbox, future: Bool) -> SurfaceAction {
        if state.scheduled { return SurfaceAction(label: "Cancel resume") { submit(.cancel, state) } }
        if state.folder != .active { return SurfaceAction(label: state.settled ? "Reopen" : "Wake") { submit(.wake, state) } }
        if state.resetMs == nil || state.attempted {
            return SurfaceAction(label: "Check usage") { limits = true }
        }
        if future { return SurfaceAction(label: "Resume at reset") { confirm = state } }
        return SurfaceAction(label: "Resume now") { submit(.resumeNow, state) }
    }

    private func submit(_ action: ChatInbox.Action, _ snapshot: ChatInbox) {
        guard pending == nil else { return }
        pending = action
        failure = nil
        Task {
            defer { pending = nil }
            do { _ = try await model.fleet.updateInbox(key, edit: snapshot.edit(action)) }
            catch {
                let prefix = action == .cancel ? "Cancellation unconfirmed. The attempt may still run. " : ""
                failure = prefix + error.localizedDescription
            }
        }
    }
}
