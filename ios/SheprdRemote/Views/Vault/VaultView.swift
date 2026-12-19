import SheprdRemoteCore
import SwiftUI
import UIKit

/// Settings > Vault: the secrets kept on this phone
/// (`docs/mobile-secret-vault-plan.md`). Names, labels, and scopes list
/// without a prompt; a value opens only with the biometric.
struct VaultView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    @AppStorage("vault.sync.enabled") private var syncEnabled = false
    @State private var syncing = false
    @State private var syncStatus: String?
    @State private var adding = false
    @State private var deleting: VaultEntry?
    @State private var resetting = false
    @State private var problem: String?

    /// The app's one vault, which chat cards answer from too.
    private var store: VaultStore { model.vault }

    var body: some View {
        List {
            if let problem {
                Section { Text(problem).foregroundStyle(.red) }
            }
            switch store.phase {
            case .loading:
                Section { ProgressView().frame(maxWidth: .infinity) }
            case let .unreadable(reason):
                Section {
                    Text("The vault cannot be read: \(reason)")
                    resetButton
                }
            case let .invalidated(names):
                InvalidatedSection(names: names) { resetButton }
            case .ready:
                if store.biometry != .available { BiometrySection(biometry: store.biometry) }
                Section("Vault Sync") {
                    Toggle("Sync with fleet", isOn: $syncEnabled)
                        .disabled(syncing)
                    Button(syncing ? "Checking fleet…" : "Sync now") { Task { await sync() } }
                        .disabled(!syncEnabled || syncing)
                    if syncEnabled {
                        Text("Badges show the sharing policy. This phone checks for updates but cannot apply them until its vault key is registered.")
                            .font(.footnote).foregroundStyle(.secondary)
                        Text(syncStatus ?? "Check for sealed updates when you open the vault.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
                .task(id: syncEnabled) { if syncEnabled { await sync() } }
                entriesSection
            }
        }
        .navigationTitle("Vault")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Add Secret", systemImage: "plus") { adding = true }
                    .disabled(!canAdd)
            }
        }
        .sheet(isPresented: $adding) {
            NavigationStack { VaultEditor(store: store, editing: nil) }
        }
        .confirmationDialog(
            deleting.map { String(localized: "Delete \($0.name)?") } ?? "",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            titleVisibility: .visible,
            presenting: deleting
        ) { entry in
            Button("Delete \(entry.name)", role: .destructive) { delete(entry) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Its value leaves this \(UIDevice.current.model). Copies already given to computers stay there.")
        }
        .confirmationDialog("Reset the vault?", isPresented: $resetting, titleVisibility: .visible) {
            Button("Reset Vault", role: .destructive) { reset() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Every secret and its value is deleted from this \(UIDevice.current.model).")
        }
        .task { await store.load() }
        .onChange(of: phase) { _, phase in if phase == .active { store.refreshBiometry() } }
        .vaultShielded()
    }

    private func sync() async {
        guard syncEnabled, !syncing else { return }
        guard let record = model.fleetMembership.record, record.admitted, !model.fleetMembership.notMember else {
            syncStatus = "Join a fleet first."
            return
        }
        syncing = true
        syncStatus = "Checking for sealed updates…"
        defer { syncing = false }
        do {
            let query = SyncPullQuery(recipient: record.member)
            let reply = try await model.fleet.call(record.through) { client, token in
                try await client.vaultSyncPull(query, bearer: token)
            }
            // Only acknowledge after authenticating, merging and committing.
            if reply.resyncRequired { syncStatus = "A new snapshot is required." }
            else if reply.envelopes.isEmpty { syncStatus = "No sealed updates waiting." }
            else { syncStatus = "Sealed updates waiting for vault key setup. No changes applied." }
        } catch {
            syncStatus = "Couldn’t check for updates. Connect to your fleet and retry."
        }
    }

    private var canAdd: Bool {
        store.phase == .ready && store.biometry == .available && store.vault.entries.count < VaultRules.maxEntries
    }

    @ViewBuilder
    private var entriesSection: some View {
        let entries = store.entries
        if entries.isEmpty {
            Section {
                ContentUnavailableView {
                    Label("No Secrets", systemImage: "lock.rectangle.stack")
                } description: {
                    Text("Keep API keys and tokens here, sealed on this \(UIDevice.current.model) and opened only with \(VaultKeys.biometryName).")
                }
            }
        } else {
            Section {
                ForEach(entries) { entry in
                    // Settings' path holds its pages only, so this link
                    // carries its destination.
                    NavigationLink {
                        VaultEntryView(store: store, id: entry.id).makesRoomForConnectionToast()
                    } label: {
                        VaultRow(entry: entry, syncEnabled: syncEnabled, scope: VaultScopeText.summary(entry.scope, computers: model.computers))
                    }
                    .swipeActions {
                        Button("Delete", systemImage: "trash", role: .destructive) { deleting = entry }
                    }
                }
            } footer: {
                Text("Values open only with \(VaultKeys.biometryName), with no passcode fallback. Names, labels, and scopes are not secret.")
            }
        }
    }

    private var resetButton: some View {
        Button("Reset Vault", role: .destructive) { resetting = true }
    }

    private func delete(_ entry: VaultEntry) {
        problem = nil
        Task {
            do { try await store.delete(entry.id) } catch { problem = error.localizedDescription }
        }
    }

    private func reset() {
        problem = nil
        Task {
            do { try await store.reset() } catch { problem = error.localizedDescription }
        }
    }
}

private struct VaultRow: View {
    let entry: VaultEntry
    let syncEnabled: Bool
    let scope: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: entry.name).font(.body.monospaced()).lineLimit(1)
            Pill(text: entry.syncLabel(enabled: syncEnabled), look: .neutral)
            if !entry.label.isEmpty {
                Text(verbatim: entry.label).font(.subheadline).lineLimit(1)
            }
            HStack(spacing: 4) {
                Text(verbatim: scope)
                Text(verbatim: "·")
                Text(Date(timeIntervalSince1970: TimeInterval(entry.updated)), format: .relative(presentation: .named))
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .lineLimit(1)
        }
    }
}

/// No biometric to open the vault with: say why, and offer Settings.
private struct BiometrySection: View {
    let biometry: VaultKeys.Biometry
    @Environment(\.openURL) private var openURL

    var body: some View {
        Section {
            Label {
                VStack(alignment: .leading, spacing: 4) {
                    Text(title).font(.headline)
                    Text("The vault opens only with \(VaultKeys.biometryName), never with the passcode alone, so a person who knows your passcode still cannot read it.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            } icon: {
                Image(systemName: "faceid").foregroundStyle(.orange)
            }
            if biometry != .unavailable, let url = URL(string: UIApplication.openSettingsURLString) {
                Button("Open Settings") { openURL(url) }
            }
        }
    }

    private var title: String {
        switch biometry {
        case .passcodeNotSet: String(localized: "Set a passcode and \(VaultKeys.biometryName)")
        case .unavailable: String(localized: "\(VaultKeys.biometryName) is not available on this \(UIDevice.current.model)")
        default: String(localized: "Set up \(VaultKeys.biometryName) in Settings")
        }
    }
}

/// The vault key stopped opening: its values are gone for good.
private struct InvalidatedSection<Reset: View>: View {
    let names: [String]
    @ViewBuilder let reset: () -> Reset

    var body: some View {
        Section {
            Text("\(VaultKeys.biometryName) changed on this \(UIDevice.current.model), so the vault key was deleted and its values cannot be recovered. Reset the vault, then add them again from where they came from, and rotate any you are unsure of.")
            reset()
        } header: {
            Text("Values Lost")
        }
        Section("Names It Held") {
            ForEach(names, id: \.self) { Text(verbatim: $0).font(.body.monospaced()) }
        }
    }
}

/// A scope in words, for rows and the detail page.
enum VaultScopeText {
    static func summary(_ scope: VaultScope, computers: [Computer]) -> String {
        var parts: [String] = []
        if scope.anyComputer {
            parts.append(String(localized: "Any computer"))
        } else if !scope.computers.isEmpty {
            parts.append(scope.computers.map { computers.displayName(forDevice: $0) ?? $0 }.joined(separator: ", "))
        }
        if !scope.repositories.isEmpty {
            parts.append(scope.repositories.count == 1
                ? String(localized: "1 repository")
                : String(localized: "\(scope.repositories.count) repositories"))
        }
        return parts.isEmpty ? String(localized: "Ask every time") : parts.joined(separator: " · ")
    }
}

extension VaultEntry {
    func syncLabel(enabled: Bool) -> String {
        switch sync {
        case .replicate: enabled ? "Synced" : "Local"
        case let .brokeredLease(owner): "Leased from \(owner)"
        case .localOnly: "Local"
        }
    }
}
