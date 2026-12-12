import SheprdRemoteCore
import SwiftUI
import UIKit

/// Opening the chat on screen in Sheprd on the computer it runs on, once
/// the phone is near that computer (`OpenNearby`): a capsule over the
/// composer offers it, the bar's button does it, or it happens on its own.
/// What each chat did during the stay is the app's (`AppModel.openNearby`),
/// so a screen built again for the same chat neither offers nor opens twice.
@MainActor
@Observable
final class OpenNearbyModel {
    private(set) var opening = false
    /// What became of the last tap, shown in the capsule for a moment.
    private(set) var outcome: Outcome?
    @ObservationIgnored private var attempt: Task<Void, Never>?
    @ObservationIgnored private var clearing: Task<Void, Never>?

    /// How often, and how long apart, an automatic open is asked again while
    /// the computer has not yet marked this phone near: the phone decides
    /// it is near before the computer hears so over Bluetooth.
    private static let tries = 6
    private static let retry = Duration.seconds(10)

    enum Outcome: Equatable {
        case shown
        case failed(String)
    }

    /// The chat opened, or its computer's nearness changed: opens it there
    /// when the setting says so, once per chat during the stay.
    func update(_ key: PaneKey, computer: Computer?, setting: OpenNearby, model: AppModel) {
        guard let computer, let visit = model.nearbyVisit(computer) else {
            stop()
            outcome = nil
            return
        }
        // Tries still waiting follow the latest choice.
        if setting != .automatic { stop() }
        // Behind the lock or in the background, it waits for the person to
        // come back (`ChatScreen` asks again then) rather than spend its turn.
        guard Self.reading,
              model.openNearby.opensOnItsOwn(key, on: computer.fingerprint, visit: visit, setting: setting)
        else { return }
        // Taken as the first request goes, so another screen for this chat
        // does not ask too.
        model.openNearby.didShow(key, on: computer.fingerprint, visit: visit)
        attempt?.cancel()
        let fleet = model.fleet
        attempt = Task { [weak self] in
            for _ in 0..<Self.tries {
                // Only for a person still reading the chat: not with the app
                // in the background or behind its lock.
                guard Self.reading else { return }
                do {
                    try await fleet.showOnComputer(key, automatic: true)
                    self?.say(.shown)
                    return
                } catch RemoteError.status(409, _) {
                    // Not near yet as the computer sees it, or not in use.
                    try? await Task.sleep(for: Self.retry)
                    if Task.isCancelled { return }
                } catch {
                    // Sheprd closed, or the chat is not on a screen there:
                    // quiet, as the person asked for nothing.
                    return
                }
            }
        }
    }

    /// The app is in front, and not behind its lock (`hidesNames` holds
    /// only while the lock is on and shut).
    private static var reading: Bool {
        UIApplication.shared.applicationState == .active && !LockState.shared.hidesNames
    }

    /// The screen went away or out of sight, or the phone did: no more
    /// automatic tries.
    func stop() {
        attempt?.cancel()
        attempt = nil
    }

    func dismiss(_ key: PaneKey, computer: Computer?, model: AppModel) {
        guard let computer, let visit = model.nearbyVisit(computer) else { return }
        model.openNearby.dismiss(key, on: computer.fingerprint, visit: visit)
    }

    /// Asks the computer to show the chat in front, at the person's tap.
    func open(_ key: PaneKey, computer: Computer?, model: AppModel) {
        guard !opening, let computer else { return }
        // The person's tap takes over from tries still waiting.
        stop()
        opening = true
        let fleet = model.fleet
        Task {
            defer { opening = false }
            do {
                try await fleet.showOnComputer(key, automatic: false)
                if let visit = model.nearbyVisit(computer) {
                    model.openNearby.didShow(key, on: computer.fingerprint, visit: visit)
                }
                say(.shown)
            } catch {
                say(.failed(error.localizedDescription))
            }
        }
    }

    private func say(_ outcome: Outcome) {
        self.outcome = outcome
        clearing?.cancel()
        clearing = Task { [weak self] in
            try? await Task.sleep(for: .seconds(4))
            guard !Task.isCancelled else { return }
            self?.outcome = nil
        }
    }
}

extension AppModel {
    /// The phone's current stay near `computer`; `nil` while away.
    /// `-demoNear YES` stands in for a desk, for the simulator.
    func nearbyVisit(_ computer: Computer) -> Int? {
        #if DEBUG
        if UserDefaults.standard.bool(forKey: "demoNear") { return 0 }
        #endif
        return presence.visit(computer.fingerprint)
    }

    /// The computer a chat runs on, as its key names it.
    func computer(for key: PaneKey) -> Computer? {
        computers.first { $0.device == key.device } ?? fleet.machines.first { $0.id == key.device }?.computer
    }
}

/// The capsule over the composer: "You're at Studio", with Open, while it
/// offers; what came of opening, for a moment after.
struct OpenNearbyCapsule: View {
    @Environment(AppModel.self) private var model
    @AppStorage(OpenNearby.key) private var setting = OpenNearby.fallback
    let key: PaneKey
    let nearby: OpenNearbyModel
    let width: CGFloat

    private var computer: Computer? { model.computer(for: key) }

    private var offering: Bool {
        guard let computer else { return false }
        return model.openNearby.showsCapsule(
            key, on: computer.fingerprint, visit: model.nearbyVisit(computer), setting: setting
        )
    }

    var body: some View {
        Group {
            if let outcome = nearby.outcome {
                result(outcome)
            } else if offering {
                offer
            }
        }
        .animation(.snappy, value: nearby.outcome)
        .animation(.snappy, value: offering)
        .haptic(.success, trigger: nearby.outcome) { _, new in new == .shown }
    }

    private var name: String {
        guard !LockState.shared.hidesNames, let computer else { return "your computer" }
        return model.computers.displayName(of: computer)
    }

    private var offer: some View {
        HStack(spacing: 10) {
            Image(systemName: "macbook.and.iphone")
                .font(.title3).foregroundStyle(.tint)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 0) {
                Text("You're at \(name)").font(.subheadline.weight(.semibold)).lineLimit(1)
                Text("Open this chat in Sheprd there").font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 8)
            Button {
                nearby.open(key, computer: computer, model: model)
            } label: {
                if nearby.opening { ProgressView().controlSize(.small) } else { Text("Open") }
            }
            .buttonStyle(.glassProminent)
            .font(.subheadline.weight(.semibold))
            .disabled(nearby.opening)
            Button {
                withAnimation(.snappy) { nearby.dismiss(key, computer: computer, model: model) }
            } label: {
                Image(systemName: "xmark").font(.caption.weight(.bold)).frame(width: 28, height: 28)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .accessibilityLabel("Not now")
        }
        .padding(.leading, 14).padding(.trailing, 8).padding(.vertical, 8)
        .glassEffect(.regular, in: .capsule)
        .frame(maxWidth: width)
        .padding(.horizontal, 16)
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }

    private func result(_ outcome: OpenNearbyModel.Outcome) -> some View {
        HStack(spacing: 10) {
            switch outcome {
            case .shown:
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                Text("Showing on \(name)").font(.subheadline.weight(.semibold)).lineLimit(1)
            case let .failed(reason):
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                Text(reason).font(.subheadline).lineLimit(2)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .glassEffect(.regular, in: .capsule)
        .frame(maxWidth: width)
        .padding(.horizontal, 16)
        .transition(.move(edge: .bottom).combined(with: .opacity))
        .accessibilityElement(children: .combine)
    }
}

/// The bar's button, while the phone is near the chat's computer.
struct OpenNearbyButton: View {
    @Environment(AppModel.self) private var model
    let key: PaneKey
    let computer: Computer
    let nearby: OpenNearbyModel
    /// A titled row of the bar's menu, rather than an icon in the bar.
    var inMenu = false

    var body: some View {
        let title = LockState.shared.hidesNames ? "Open on your computer" : "Open on \(model.computers.displayName(of: computer))"
        Button {
            nearby.open(key, computer: computer, model: model)
        } label: {
            if inMenu {
                Label(title, systemImage: "macbook.and.iphone")
            } else {
                Image(systemName: "macbook.and.iphone").modifier(BarButtonFrame())
            }
        }
        .disabled(nearby.opening)
        .accessibilityLabel(title)
    }
}
