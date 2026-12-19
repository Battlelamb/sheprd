import SheprdRemoteCore
import SwiftUI
import UIKit

/// One secret: its details, its value behind the biometric, edit, and
/// delete.
struct VaultEntryView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let store: VaultStore
    let id: String
    @AppStorage("vault.sync.enabled") private var syncEnabled = false
    @State private var rotating = false
    @State private var confirmingRemove = false
    @State private var results: [String: VaultResult] = [:]
    @State private var editing = false
    @State private var confirmingDelete = false
    @State private var deleting = false
    @State private var problem: String?

    var body: some View {
        Group {
            if let entry = store.vault.entry(id) {
                list(entry)
            } else {
                ContentUnavailableView("Secret Deleted", systemImage: "lock.rectangle.stack")
            }
        }
        .navigationTitle(store.vault.entry(id)?.name ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .vaultShielded()
    }

    private func list(_ entry: VaultEntry) -> some View {
        List {
            VaultValueSection(store: store, entry: entry)
            Pill(text: entry.syncLabel(enabled: syncEnabled), look: .neutral)
            locations(entry)
            Section {
                if !entry.label.isEmpty { LabeledContent("Label") { Text(verbatim: entry.label) } }
                LabeledContent("Default Destination") { Text(verbatim: entry.defaultDestination).font(.body.monospaced()) }
                LabeledContent("Updated") { Text(date(entry.updated), format: .dateTime) }
                LabeledContent("Created") { Text(date(entry.created), format: .dateTime) }
            }
            Section("Offered To") {
                if entry.scope.anyComputer {
                    Text("Any computer")
                } else if entry.scope.computers.isEmpty {
                    Text("No computer: asks every time")
                } else {
                    ForEach(entry.scope.computers, id: \.self) { device in
                        Text(verbatim: model.computers.displayName(forDevice: device) ?? device)
                    }
                }
                ForEach(entry.scope.repositories, id: \.self) { repository in
                    Label { Text(verbatim: repository).lineLimit(1).truncationMode(.middle) } icon: { Image(systemName: "folder") }
                }
            }
            if !entry.note.isEmpty {
                Section("Note") { Text(verbatim: entry.note) }
            }
            Section {
                Button(role: .destructive) {
                    confirmingDelete = true
                } label: {
                    HStack {
                        Text("Delete Secret")
                        if deleting { Spacer(); ProgressView() }
                    }
                }
                .disabled(deleting || rotating)
                if let problem { Text(problem).foregroundStyle(.red) }
            }
        }
        .toolbar {
            ToolbarItem(placement: .primaryAction) { Button("Edit") { editing = true }.disabled(rotating) }
        }
        .sheet(isPresented: $editing) {
            NavigationStack { VaultEditor(store: store, editing: entry) }
        }
        .confirmationDialog("Delete \(entry.name)?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete \(entry.name)", role: .destructive) { delete() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Its value leaves this \(UIDevice.current.model). Copies already given to computers stay there.")
        }
    }

    @ViewBuilder
    private func locations(_ entry: VaultEntry) -> some View {
        let copies = entry.deliveries.filter { $0.state == .written && $0.entryID == entry.id }
        if !copies.isEmpty || !results.isEmpty {
            Section("Delivery locations") {
                ForEach(copies.indices, id: \.self) { index in
                    let copy = copies[index]
                    let name = model.computers.displayName(forDevice: copy.computer) ?? copy.computer
                    LabeledContent(name, value: "\(copy.dest) · #\(copy.generation)")
                }
                ForEach(results.keys.sorted(), id: \.self) { place in
                    LabeledContent(place, value: results[place]?.title ?? "")
                }
                if rotating { ProgressView("Contacting computers…") }
                if !copies.isEmpty {
                    Button("Update everywhere") { rotate(copies, remove: false) }
                        .disabled(rotating || !entry.canSend)
                    Button("Remove everywhere", role: .destructive) { confirmingRemove = true }
                        .disabled(rotating)
                        .alert("Remove all delivered copies?", isPresented: $confirmingRemove) {
                            Button("Remove everywhere", role: .destructive) { rotate(copies, remove: true) }
                            Button("Cancel", role: .cancel) {}
                        } message: {
                            Text("The vault entry and newer copies will stay.")
                        }
                }
            }
        }
    }

    private func rotate(_ copies: [VaultDelivery], remove: Bool) {
        guard !rotating else { return }
        rotating = true
        problem = nil
        results = [:]
        let jobs = copies.map { copy in
            let pin = copy.fingerprint ?? model.computers.first { $0.device == copy.computer }?.fingerprint.hex ?? ""
            return VaultDestination(id: id, device: copy.computer, pin: pin, previous: copy, remove: remove)
        }
        Task {
            defer { rotating = false }
            do {
                try await store.runBatch(jobs, via: model.fleet, reason: remove ? "Remove delivered copies" : "Update delivered copies") { index, result in
                    let copy = copies[index]
                    let name = model.computers.displayName(forDevice: copy.computer) ?? copy.computer
                    results["\(name) · \(copy.dest) · \(index + 1)"] = result
                }
            } catch {
                problem = "Couldn’t complete the request. Try again."
            }
        }
    }

    private func date(_ seconds: Int64) -> Date { Date(timeIntervalSince1970: TimeInterval(seconds)) }

    private func delete() {
        deleting = true
        problem = nil
        Task {
            do {
                try await store.delete(id)
                dismiss()
            } catch {
                problem = error.localizedDescription
            }
            deleting = false
        }
    }
}

/// The value: hidden until the biometric, then shown for 30 seconds, never
/// copied. It hides early when the screen goes away or the app leaves the
/// foreground.
private struct VaultValueSection: View {
    static let shownFor: Duration = .seconds(30)

    @Environment(\.scenePhase) private var phase
    let store: VaultStore
    let entry: VaultEntry
    @State private var asking = false
    @State private var shown: VaultSecret?
    @State private var until = Date()
    @State private var hiding: Task<Void, Never>?
    @State private var problem: String?

    var body: some View {
        Section {
            if let shown {
                Text(verbatim: shown.text)
                    .font(.body.monospaced())
                    .textSelection(.disabled)
                    .privacySensitive()
                    .accessibilityLabel("Value")
                Button("Hide Value", systemImage: "eye.slash") { hide() }
            } else {
                Text(verbatim: "••••••••••••").foregroundStyle(.secondary).accessibilityLabel("Value hidden")
                Button {
                    reveal()
                } label: {
                    HStack {
                        Label("Show Value", systemImage: "eye")
                        if asking { Spacer(); ProgressView() }
                    }
                }
                .disabled(asking)
            }
            if let problem { Text(problem).foregroundStyle(.red) }
        } header: {
            Text("Value")
        } footer: {
            if shown != nil {
                let now = Date()
                Text("Hides in \(Text(timerInterval: now...max(until, now), countsDown: true)).")
            } else {
                Text("Shows for 30 seconds after \(VaultKeys.biometryName).")
            }
        }
        .onDisappear { hide() }
        .onChange(of: phase) { _, phase in if phase == .background { hide() } }
    }

    private func reveal() {
        // The tap shows at once; the biometric sheet follows.
        asking = true
        problem = nil
        Task {
            defer { asking = false }
            do {
                let secret = try await store.reveal(entry.id)
                shown = secret
                until = Date().addingTimeInterval(TimeInterval(Self.shownFor.components.seconds))
                hiding?.cancel()
                hiding = Task {
                    try? await Task.sleep(for: Self.shownFor)
                    if !Task.isCancelled { hide() }
                }
            } catch VaultKeys.Failure.cancelled {
                // The person said no; nothing to explain.
            } catch {
                problem = error.localizedDescription
            }
        }
    }

    private func hide() {
        hiding?.cancel()
        hiding = nil
        shown = nil
    }
}
