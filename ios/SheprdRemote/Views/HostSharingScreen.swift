import SheprdRemoteCore
import SwiftUI

/// The Home feed carries only a request identifier. Always read current
/// details over the selected computer's authenticated link before review.
struct HostSharingNotice: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    @State private var showing: FleetSignals.HostRequest?
    @State private var dismissed = Set<UUID>()

    var body: some View {
        let requests = model.fleet.signals.hostRequests
        ZStack {
            if phase == .active, !LockState.shared.locked,
               let item = requests.first(where: { !dismissed.contains($0.id) }) {
                ToastCapsule(
                    lead: .symbol("macwindow.on.rectangle", Tokens.Tone.attention),
                    title: "Mac access requested",
                    action: SurfaceAction(label: "Review") { showing = item },
                    tap: { showing = item }, close: { dismissed.insert(item.id) }
                ) { Text(verbatim: item.name) }
                .padding(.horizontal, Tokens.Space.xl)
            }
        }
        .onChange(of: requests) { _, next in dismissed.formIntersection(next.map(\.id)) }
        .sheet(item: $showing) { item in
            NavigationStack { HostSharingScreen(device: item.device) }
        }
    }
}

struct HostSharingScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    @Environment(\.dismiss) private var dismiss
    let device: String
    @State private var review = HostSharingReview()
    @State private var confirmation: HostSharingStatus.Session?
    @State private var image: UIImage?
    @State private var imageID: UUID?
    @State private var frameProblem = false
    @State private var expanded = false

    private var machine: Fleet.Machine? { model.fleet.machines.first { $0.id == device } }
    private var online: Bool { machine.map { Fleet.isOnline($0.status) && !$0.stale } ?? false }
    private var visible: Bool { phase == .active && !LockState.shared.locked && online }
    private var host: String { machine?.computer.name ?? "Mac" }
    private var watching: UUID? { visible ? review.watching : nil }

    var body: some View {
        // Keep both network tasks mounted when the picture expands.
        ZStack {
            if expanded, watching != nil {
                viewer
            } else {
                details
            }
        }
        .task(id: visible ? review.generation : nil) {
            guard visible else { review = HostSharingReview(); confirmation = nil; return }
            await followStatus()
        }
        .task(id: watching) {
            image = nil
            frameProblem = false
            guard let id = watching else { expanded = false; return }
            await followFrames(id)
        }
    }

    private var details: some View {
        List {
            Section {
                Label(host, systemImage: "desktopcomputer").font(.headline)
                if !online {
                    Label("Computer offline", systemImage: "wifi.slash")
                } else if visible {
                    if let problem = review.problem {
                        Text(problem).foregroundStyle(Tokens.StatusInk.blocked)
                        Button("Refresh") { review = HostSharingReview() }
                    } else if let status = review.status {
                        if status.epoch == nil {
                            Text("Sharing is off for this device. In Sheprd Host Sharing on your Mac, choose Find phones, select this device and start sharing.")
                        } else if status.session == nil {
                            Label("Waiting for an agent", systemImage: "clock")
                        }
                    } else {
                        ProgressView("Checking Mac access…")
                    }
                    if let action = review.pending {
                        ProgressView(action.progress)
                    }
                }
            }
            if visible, let status = review.status, let epoch = status.epoch {
                if let session = status.session {
                    if session.active {
                        Section("Active session") {
                            Label(session.label, systemImage: session.control ? "keyboard" : "eye")
                            Text(session.control ? "Viewing and controlling this Mac" : "Viewing the main display")
                            if watching != nil {
                                Button { expanded = true } label: {
                                    picture
                                        .frame(maxWidth: .infinity)
                                        .overlay(alignment: .bottomTrailing) {
                                            Image(systemName: "arrow.up.left.and.arrow.down.right")
                                                .padding(Tokens.Space.m).background(.regularMaterial, in: Circle())
                                        }
                                }
                                .buttonStyle(.plain)
                                .disabled(image == nil)
                                .accessibilityLabel("Expand live display")
                            }
                        }
                    } else {
                        Section("Approval requested") {
                            BannerCard(
                                symbol: session.control ? "keyboard" : "eye",
                                tint: Tokens.Tone.attention,
                                title: session.label,
                                message: session.warning
                            )
                            Button("Allow this session") { confirmation = session }
                            Button("Deny and revoke key", role: .destructive) { submit(.deny(session.id)) }
                        }
                        .disabled(review.pending != nil)
                    }
                }
                Section {
                    Button("Stop sharing", role: .destructive) { submit(.stop(epoch)) }
                        .disabled(review.pending != nil)
                } footer: {
                    Text("Disconnects all agents until sharing is restarted on the Mac. Revoke saved keys on the Mac to remove access permanently.")
                }
            }
        }
        .navigationTitle("Host Sharing")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
        }
        .confirmationDialog("Allow access to \(host)?", isPresented: Binding(
            get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }
        ), titleVisibility: .visible, presenting: confirmation) { session in
            Button(session.control ? "Allow view and control" : "Allow viewing") { submit(.allow(session.id)) }
        } message: { session in Text("\(session.label) · \(session.warning)") }
    }

    private var viewer: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            if let image, imageID == watching, visible {
                ZoomableImage(image: image, tapped: {}, closed: { expanded = false }).privacySensitive()
            } else {
                picture.foregroundStyle(.white)
            }
        }
        .navigationTitle(host)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Done") { expanded = false } }
            if let epoch = review.status?.epoch {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Stop sharing", role: .destructive) { expanded = false; submit(.stop(epoch)) }
                }
            }
        }
    }

    @ViewBuilder private var picture: some View {
        if visible, let image, imageID == watching {
            Image(uiImage: image).resizable().scaledToFit().privacySensitive()
        } else if frameProblem {
            Label("Reconnecting to display…", systemImage: "arrow.clockwise")
        } else {
            ProgressView("Opening live display…")
        }
    }

    private func submit(_ action: HostSharingAction) {
        guard visible, let generation = review.begin(action) else { return }
        Task {
            do {
                guard visible, generation == review.generation else { return }
                let result: HostSharingStatus = try await model.fleet.call(device) { client, token in
                    try await client.send("POST", "/api/v2/host-sharing", body: action, bearer: token, timeout: 7)
                }
                guard visible else { return }
                review.receive(result, generation: generation)
            } catch {
                review.fail("Couldn’t confirm the change. Refresh to check the current session.", generation: generation)
            }
        }
    }

    private func followStatus() async {
        let generation = review.generation
        while !Task.isCancelled, visible, generation == review.generation, review.problem == nil {
            if review.pending == nil {
                do {
                    let next: HostSharingStatus = try await model.fleet.call(device) { client, token in
                        try await client.send("GET", "/api/v2/host-sharing", bearer: token, timeout: 6)
                    }
                    guard !Task.isCancelled, visible, generation == review.generation else { return }
                    if confirmation != next.session { confirmation = nil }
                    if review.status != next { review.receive(next, generation: generation) }
                } catch {
                    guard !Task.isCancelled else { return }
                    review.fail("Can’t reach Host Sharing. Check Remote Control and update Sheprd on the Mac.", generation: generation)
                    return
                }
            }
            try? await Task.sleep(for: .seconds(1))
        }
    }

    private func followFrames(_ id: UUID) async {
        var pacer = MachineFramePacer()
        var hash: String?
        while !Task.isCancelled, watching == id {
            let since = hash
            let start = ContinuousClock.now
            do {
                let result = try await model.fleet.call(device) { client, token in
                    try await client.sharedMacFrame(id: id, since: since, bearer: token)
                }
                guard !Task.isCancelled, watching == id else { return }
                if case let .image(data, _, _, _) = result {
                    guard let decoded = safeDecodeMachineImage(data) else { throw URLError(.cannotDecodeContentData) }
                    imageID = id
                    image = decoded
                }
                hash = result.hash
                frameProblem = false
                let elapsed = (ContinuousClock.now - start).components
                let ms = UInt64(max(0, elapsed.seconds * 1000 + elapsed.attoseconds / 1_000_000_000_000_000))
                let delay = pacer.record(changed: result.changed, rttMs: ms, expanded: expanded)
                try await Task.sleep(for: .milliseconds(delay))
            } catch {
                guard !Task.isCancelled, watching == id else { return }
                image = nil
                hash = nil
                frameProblem = true
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }
}

private extension HostSharingStatus.Session {
    var warning: String {
        control ? "Can see the main display and use your keyboard and mouse in any app, including Terminal."
                : "Can see your main display, including private windows and notifications."
    }
}

private extension HostSharingAction {
    var progress: String {
        switch self {
        case .allow: "Approving this session…"
        case .deny: "Revoking the agent’s key…"
        case .stop: "Stopping all sharing…"
        }
    }
}
