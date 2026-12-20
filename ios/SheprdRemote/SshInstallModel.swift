import Foundation
import SheprdFleetLog
import SheprdRelay
import SheprdRemoteCore
import UIKit

/// An active SSH host installation shown in Workspaces while running.
struct PendingSshInstall: Equatable, Identifiable {
    let id: String
    let target: String
    let title: String
    let subtitle: String
    let progress: Double
    let elapsedSeconds: Int
}

/// A failed SSH host installation kept visible in Workspaces until dismissed or retried.
struct FailedSshInstall: Equatable, Identifiable {
    let id: String
    let target: String
    let message: String
}

/// What Workspaces shows for an active or recently failed SSH installation.
enum WorkspaceSshEntry: Equatable {
    case installing(PendingSshInstall)
    case failed(FailedSshInstall)

    var id: String {
        switch self {
        case let .installing(item): item.id
        case let .failed(item): item.id
        }
    }
}

/// First-time host key awaiting explicit TOFU confirmation before auth.
struct PendingHostKeyTrust: Equatable {
    let target: SshTarget
    let hostKey: SshHostKeyInfo
}

/// Host key that changed compared to our pinned fingerprint (MITM protection).
struct HostKeyMismatchAlert: Equatable {
    let target: SshTarget
    let previous: SshHostKeyInfo
    let presented: SshHostKeyInfo
}

/// Authentication method chosen in the SSH install form.
enum SshAuthChoice: String, CaseIterable, Identifiable {
    case privateKey
    case password

    var id: String { rawValue }
    var label: String {
        switch self {
        case .privateKey: "SSH Key"
        case .password: "Password"
        }
    }
}

/// Coordinates native SSH host installation on iOS: target parsing, Keychain-backed
/// SSH key generation/import, strict TOFU host-key pinning, live Rust SSH install
/// streaming via `SshInstallerFFI`, Keychain-signed relay enrollment, and zero-touch
/// registration into `AppModel`.
@MainActor
@Observable
final class SshInstallModel {
    private static let keyAccount = "ssh.install.privateKey"
    private static let keyMetaKey = "ssh.install.keyMeta"
    private static let knownHostsKey = "ssh.install.knownHosts"
    private static let recentHostsKey = "ssh.install.recentHosts"

    struct SavedKeyMeta: Codable, Equatable {
        let algorithm: String
        let publicKeyOpenssh: String
        let fingerprintSha256: String
    }

    var targetText = ""
    var authChoice: SshAuthChoice = .privateKey
    var pastedPrivateKey = ""
    var keyPassphrase = ""
    /// Kept strictly in memory; cleared immediately after auth or cancel.
    var password = ""
    var enableRelays = true
    var selectedAgents: Set<CodingAgentChoice> = []

    private(set) var savedKeyMeta: SavedKeyMeta?
    private(set) var knownHosts: [String: SshHostKeyInfo] = [:]
    private(set) var recentHosts: [String] = []

    private(set) var probingHostKey = false
    private(set) var startingInstall = false
    private(set) var pendingTrust: PendingHostKeyTrust?
    private(set) var hostKeyMismatch: HostKeyMismatchAlert?

    private(set) var snapshot: SshInstallSnapshot?
    private(set) var elapsedSeconds = 0
    private(set) var installingTarget: String?
    private(set) var failedInstall: FailedSshInstall?
    private(set) var completedComputerName: String?
    private(set) var completedUsedRelay = false
    private(set) var errorMessage: String?

    @ObservationIgnored private var loaded = false
    @ObservationIgnored private var activeJobID: String?
    @ObservationIgnored private var activeTask: Task<Void, Never>?
    @ObservationIgnored private var timerTask: Task<Void, Never>?
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var backgroundTaskID: UIBackgroundTaskIdentifier = .invalid

    var isInstalling: Bool {
        if probingHostKey || startingInstall { return true }
        guard let phase = snapshot?.phase else { return false }
        switch phase {
        case .connecting, .preflight, .installing, .enrolling, .awaitingRelaySignature:
            return true
        case .done, .failed, .cancelled:
            return false
        }
    }

    var hasKeyMaterial: Bool {
        savedKeyMeta != nil || !pastedPrivateKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var canStart: Bool {
        guard !isInstalling, pendingTrust == nil, hostKeyMismatch == nil else { return false }
        let trimmedTarget = targetText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTarget.isEmpty else { return false }
        switch authChoice {
        case .privateKey: return hasKeyMaterial
        case .password: return !password.isEmpty
        }
    }

    var workspaceEntry: WorkspaceSshEntry? {
        if isInstalling, let target = installingTarget {
            return .installing(PendingSshInstall(
                id: "ssh/\(generation)",
                target: target,
                title: snapshot?.message ?? "Starting SSH install…",
                subtitle: "SSH install · Tap for live progress",
                progress: snapshot?.progress ?? 0.05,
                elapsedSeconds: elapsedSeconds
            ))
        }
        if let failed = failedInstall {
            return .failed(failed)
        }
        return nil
    }

    var hasWorkspaceEntry: Bool { workspaceEntry != nil }

    func loadSavedStateIfNeeded() {
        guard !loaded else { return }
        loaded = true
        if let data = UserDefaults.standard.data(forKey: Self.keyMetaKey),
           let meta = try? JSONDecoder().decode(SavedKeyMeta.self, from: data),
           (try? Keychain.read(Self.keyAccount, group: nil)) != nil
        {
            savedKeyMeta = meta
        }
        if let data = UserDefaults.standard.data(forKey: Self.knownHostsKey),
           let map = try? JSONDecoder().decode([String: SshHostKeyInfo].self, from: data)
        {
            knownHosts = map
        }
        recentHosts = UserDefaults.standard.stringArray(forKey: Self.recentHostsKey) ?? []
    }

    /// Generates a new Ed25519 SSH keypair on-device and stores the private half in Keychain.
    func generateSavedKey() {
        errorMessage = nil
        let deviceName = UIDevice.current.name
            .replacingOccurrences(of: " ", with: "-")
            .lowercased()
        do {
            let pair = try SshInstallerFFI.generateKey(comment: "sheprd-\(deviceName)")
            try Keychain.write(Data(pair.privateKeyOpenssh.utf8), account: Self.keyAccount, group: nil)
            let meta = SavedKeyMeta(
                algorithm: pair.algorithm,
                publicKeyOpenssh: pair.publicKeyOpenssh,
                fingerprintSha256: pair.fingerprintSha256
            )
            persistKeyMeta(meta)
            pastedPrivateKey = ""
            keyPassphrase = ""
            authChoice = .privateKey
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Validates and saves a pasted or imported private key into Keychain.
    func saveImportedKey(_ rawKey: String, passphrase: String? = nil) {
        errorMessage = nil
        do {
            let inspected = try SshInstallerFFI.inspectKey(
                privateKey: rawKey,
                passphrase: passphrase?.isEmpty == true ? nil : passphrase
            )
            try Keychain.write(Data(rawKey.utf8), account: Self.keyAccount, group: nil)
            let meta = SavedKeyMeta(
                algorithm: inspected.algorithm,
                publicKeyOpenssh: inspected.publicKeyOpenssh,
                fingerprintSha256: inspected.fingerprintSha256
            )
            persistKeyMeta(meta)
            pastedPrivateKey = ""
            authChoice = .privateKey
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func forgetSavedKey() {
        try? Keychain.delete(Self.keyAccount, group: nil)
        UserDefaults.standard.removeObject(forKey: Self.keyMetaKey)
        savedKeyMeta = nil
    }

    func forgetHostKey(for hostID: String) {
        knownHosts.removeValue(forKey: hostID)
        persistKnownHosts()
    }

    /// Applies a Bonjour-discovered host into the target field, preserving any typed username.
    func applyDiscoveredHost(_ discovered: DiscoveredSshHost) {
        let trimmed = targetText.trimmingCharacters(in: .whitespacesAndNewlines)
        let prefix: String
        if let at = trimmed.lastIndex(of: "@") {
            prefix = String(trimmed[...at])
        } else {
            prefix = ""
        }
        let hostPart = discovered.port != 22 && discovered.host.contains(":") && !discovered.host.hasPrefix("[")
            ? "[\(discovered.host)]"
            : discovered.host
        targetText = discovered.port == 22
            ? "\(prefix)\(hostPart)"
            : "\(prefix)\(hostPart):\(discovered.port)"
    }

    /// Probes the server host key first (TOFU), then either prompts for trust or starts installation.
    func beginInstall(into appModel: AppModel) {
        guard !isInstalling else { return }
        errorMessage = nil
        completedComputerName = nil
        failedInstall = nil
        pendingTrust = nil
        hostKeyMismatch = nil

        let target: SshTarget
        do {
            target = try SshTarget.parse(targetText)
        } catch {
            errorMessage = error.localizedDescription
            return
        }

        // Immediate synchronous UI feedback (<50 ms).
        generation &+= 1
        let gen = generation
        probingHostKey = true
        installingTarget = target.displaySpec

        activeTask = Task { [weak self] in
            guard let self else { return }
            do {
                let hostKey = try await Task.detached(priority: .userInitiated) {
                    try SshInstallerFFI.probeHostKey(host: target.host, port: target.port)
                }.value
                try Task.checkCancellation()
                guard self.generation == gen else { return }
                self.probingHostKey = false

                let hostID = target.hostKeyID
                if let pinned = self.knownHosts[hostID] {
                    if pinned.fingerprintSha256 == hostKey.fingerprintSha256 {
                        self.startVerifiedInstall(target: target, hostKey: hostKey, into: appModel)
                    } else {
                        self.hostKeyMismatch = HostKeyMismatchAlert(
                            target: target,
                            previous: pinned,
                            presented: hostKey
                        )
                    }
                } else {
                    self.pendingTrust = PendingHostKeyTrust(target: target, hostKey: hostKey)
                }
            } catch is CancellationError {
                if self.generation == gen { self.probingHostKey = false }
            } catch {
                if self.generation == gen {
                    self.probingHostKey = false
                    self.errorMessage = error.localizedDescription
                }
            }
        }
    }

    /// User confirmed the first-seen host key fingerprint; pin it and proceed.
    func trustPendingHostKey(into appModel: AppModel) {
        guard let pending = pendingTrust else { return }
        pendingTrust = nil
        knownHosts[pending.target.hostKeyID] = pending.hostKey
        persistKnownHosts()
        startVerifiedInstall(target: pending.target, hostKey: pending.hostKey, into: appModel)
    }

    /// User explicitly chose to replace a changed host key (after server reinstall).
    func replaceChangedHostKey(into appModel: AppModel) {
        guard let mismatch = hostKeyMismatch else { return }
        hostKeyMismatch = nil
        knownHosts[mismatch.target.hostKeyID] = mismatch.presented
        persistKnownHosts()
        startVerifiedInstall(target: mismatch.target, hostKey: mismatch.presented, into: appModel)
    }

    func dismissTrustPrompt() {
        pendingTrust = nil
        hostKeyMismatch = nil
    }

    func cancelInstall() {
        generation &+= 1
        activeTask?.cancel()
        activeTask = nil
        if let jobID = activeJobID {
            activeJobID = nil
            Task.detached { _ = try? SshInstallerFFI.cancelInstall(jobID: jobID) }
        }
        password = ""
        probingHostKey = false
        startingInstall = false
        pendingTrust = nil
        hostKeyMismatch = nil
        snapshot = nil
        installingTarget = nil
        failedInstall = nil
        stopTimer()
        endBackgroundTask()
    }

    func startAnother() {
        completedComputerName = nil
        completedUsedRelay = false
        snapshot = nil
        errorMessage = nil
    }

    func dismissFailedInstall() {
        failedInstall = nil
    }

    private func startVerifiedInstall(target: SshTarget, hostKey: SshHostKeyInfo, into appModel: AppModel) {
        guard !isInstalling else { return }
        let auth: SshAuthMethod
        switch authChoice {
        case .privateKey:
            let pasted = pastedPrivateKey.trimmingCharacters(in: .whitespacesAndNewlines)
            let pem: String
            if !pasted.isEmpty {
                pem = pasted
            } else if let data = try? Keychain.read(Self.keyAccount, group: nil),
                      let stored = String(data: data, encoding: .utf8)
            {
                pem = stored
            } else {
                errorMessage = "Generate, import, or paste an SSH private key first."
                return
            }
            let pass = keyPassphrase.isEmpty ? nil : keyPassphrase
            auth = .privateKey(privateKey: pem, passphrase: pass)
        case .password:
            guard !password.isEmpty else {
                errorMessage = "Enter the SSH password."
                return
            }
            auth = .password(password)
        }

        // Wipe in-memory secret inputs immediately after capturing them for this job.
        password = ""
        keyPassphrase = ""

        generation &+= 1
        let gen = generation
        startingInstall = true
        snapshot = nil
        errorMessage = nil
        failedInstall = nil
        completedComputerName = nil
        installingTarget = target.displaySpec
        elapsedSeconds = 0
        startTimer(for: gen)
        beginBackgroundTask()
        recordRecentHost(target.displaySpec)

        let agents = CodingAgentChoice.allCases
            .filter { selectedAgents.contains($0) }
            .map(\.rawValue)
        let wantRelays = enableRelays
        let deviceName = UIDevice.current.name
        let savedRelays = appModel.savedRelays.relays

        activeTask = Task { [weak self] in
            guard let self else { return }
            do {
                let deviceKey = try DeviceKey.create()
                let publicKeyB64 = DeviceKeyEncoding.publicKey(deviceKey.publicKey)
                let relayKeys = RelayKeyPair()

                var relayConfigs: [SshRelayConfigEntry] = []
                if wantRelays {
                    let isPublicSheprdRelay: (RelayEndpoint) -> Bool = {
                        $0.host == "relay.sheprd.org" || $0.host.hasSuffix(".relay.sheprd.org")
                    }
                    let needsDirectory = savedRelays.isEmpty || savedRelays.contains(where: isPublicSheprdRelay)
                    var pinsByEndpoint: [String: (name: String?, pin: String?)] = [:]
                    var verifiedPublic: [PublicRelayDirectory.Entry] = []
                    if needsDirectory {
                        do {
                            let directory = try await PublicRelayDownload.fetch(kept: nil)
                            verifiedPublic = directory.relays
                            pinsByEndpoint = Dictionary(
                                uniqueKeysWithValues: directory.relays.map {
                                    ($0.endpoint.description, ($0.name, $0.quicPin))
                                }
                            )
                        } catch {
                            throw SshInstallerError(
                                code: "relay_directory",
                                message: "Could not verify Sheprd relay certificate pins. Retry, or turn off Reach Over Relays for direct-only pairing."
                            )
                        }
                    }
                    if savedRelays.isEmpty {
                        relayConfigs = verifiedPublic.prefix(4).compactMap { entry in
                            guard let pin = entry.quicPin, !pin.isEmpty else { return nil }
                            return SshRelayConfigEntry(
                                endpoint: entry.endpoint.description,
                                name: entry.name,
                                pin: pin
                            )
                        }
                        if relayConfigs.isEmpty {
                            throw SshInstallerError(
                                code: "relay_directory",
                                message: "No pinned Sheprd relays were returned by the signed directory. Retry, or turn off Reach Over Relays."
                            )
                        }
                    } else {
                        relayConfigs = try savedRelays.map { relay in
                            let key = relay.description
                            let meta = pinsByEndpoint[key]
                            if isPublicSheprdRelay(relay) && (meta?.pin ?? "").isEmpty {
                                throw SshInstallerError(
                                    code: "relay_pin_missing",
                                    message: "Could not verify a certificate pin for \(key). Retry, or turn off Reach Over Relays."
                                )
                            }
                            return SshRelayConfigEntry(
                                endpoint: key,
                                name: meta?.name,
                                pin: meta?.pin
                            )
                        }
                    }
                }

                let request = SshInstallRequest(
                    target: target,
                    auth: auth,
                    expectedHostKey: hostKey.fingerprintSha256,
                    phone: SshPhoneEnrollment(name: deviceName, publicKey: publicKeyB64),
                    agents: agents,
                    relays: relayConfigs,
                    enableRelays: wantRelays && !relayConfigs.isEmpty
                )

                let jobID = try await Task.detached(priority: .userInitiated) {
                    try SshInstallerFFI.startInstall(request)
                }.value
                guard self.generation == gen else {
                    _ = try? SshInstallerFFI.cancelInstall(jobID: jobID)
                    return
                }
                self.activeJobID = jobID

                var submittedRelay = false
                while !Task.isCancelled && self.generation == gen {
                    let snap = try await Task.detached(priority: .userInitiated) {
                        try SshInstallerFFI.pollInstall(jobID: jobID)
                    }.value
                    guard self.generation == gen else { return }
                    self.startingInstall = false
                    self.snapshot = snap

                    if snap.phase == .awaitingRelaySignature, !submittedRelay, let enrolled = snap.enrolled {
                        submittedRelay = true
                        let signedJSON = Self.buildSignedRelayRequest(
                            enrolled: enrolled,
                            deviceKey: deviceKey,
                            relayKeys: relayKeys
                        )
                        try await Task.detached(priority: .userInitiated) {
                            try SshInstallerFFI.submitRelayEnroll(jobID: jobID, signedRequestJSON: signedJSON)
                        }.value
                    }

                    switch snap.phase {
                    case .done:
                        guard let enrolled = snap.enrolled,
                              let fingerprint = Fingerprint(enrolled.fingerprint)
                        else {
                            throw SshInstallerError(code: "enroll", message: "Host returned an invalid certificate fingerprint.")
                        }
                        let relayRecord: RelayRecord? = snap.relayInfo.flatMap { info in
                            let apiInfo = API.RelayInfo(
                                identity: info.identity,
                                relays: info.relays,
                                route: info.route
                            )
                            return RelayRecord.make(from: apiInfo, keys: relayKeys)
                        }
                        let computer = Computer(
                            device: enrolled.device,
                            name: enrolled.computer,
                            origins: enrolled.origins,
                            fingerprint: fingerprint,
                            keyKind: deviceKey.kind,
                            keyData: deviceKey.data,
                            relay: relayRecord
                        )
                        _ = appModel.addDeployedServer(computer, relayURL: nil)
                        self.completedComputerName = enrolled.computer
                        self.completedUsedRelay = relayRecord != nil
                        self.finish(for: gen)
                        return
                    case .failed:
                        throw SshInstallerError(
                            code: snap.errorCode ?? "remote_failed",
                            message: snap.error ?? snap.message
                        )
                    case .cancelled:
                        self.finish(for: gen)
                        return
                    default:
                        try await Task.sleep(for: .milliseconds(350))
                    }
                }
            } catch is CancellationError {
                self.finish(for: gen)
            } catch {
                if self.generation == gen {
                    let msg = error.localizedDescription
                    self.errorMessage = msg
                    self.failedInstall = FailedSshInstall(
                        id: "ssh-failed/\(gen)",
                        target: target.displaySpec,
                        message: msg
                    )
                    self.finish(for: gen)
                }
            }
        }
    }

    private static func buildSignedRelayRequest(
        enrolled: SshEnrolledHost,
        deviceKey: DeviceKey,
        relayKeys: RelayKeyPair
    ) -> String? {
        guard let fingerprint = Fingerprint(enrolled.fingerprint),
              let enrollment = relayKeys.enrollment
        else { return nil }
        let keys = API.RelayKeys(dial: enrollment.dial, tunnel: enrollment.tunnel)
        let nowMs = UInt64(Date.now.timeIntervalSince1970 * 1000)
        guard let msg = HostRelay.message(
            fingerprint: fingerprint,
            device: enrolled.device,
            keys: keys,
            signedMs: nowMs
        ),
            let sig = try? deviceKey.signature(for: msg)
        else { return nil }
        let req = API.HostRelayRequest(
            fingerprint: enrolled.fingerprint,
            device: enrolled.device,
            keys: keys,
            signedMs: nowMs,
            signature: Base64URL.encode(sig.rawRepresentation)
        )
        guard let data = try? JSONEncoder().encode(req) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    private func persistKeyMeta(_ meta: SavedKeyMeta) {
        savedKeyMeta = meta
        if let data = try? JSONEncoder().encode(meta) {
            UserDefaults.standard.set(data, forKey: Self.keyMetaKey)
        }
    }

    private func persistKnownHosts() {
        if let data = try? JSONEncoder().encode(knownHosts) {
            UserDefaults.standard.set(data, forKey: Self.knownHostsKey)
        }
    }

    private func recordRecentHost(_ spec: String) {
        recentHosts.removeAll { $0 == spec }
        recentHosts.insert(spec, at: 0)
        if recentHosts.count > 6 { recentHosts = Array(recentHosts.prefix(6)) }
        UserDefaults.standard.set(recentHosts, forKey: Self.recentHostsKey)
    }

    private func startTimer(for gen: UInt64) {
        stopTimer()
        timerTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled, let self, self.generation == gen else { break }
                self.elapsedSeconds += 1
            }
        }
    }

    private func stopTimer() {
        timerTask?.cancel()
        timerTask = nil
    }

    private func finish(for gen: UInt64) {
        guard generation == gen else { return }
        activeTask = nil
        activeJobID = nil
        probingHostKey = false
        startingInstall = false
        stopTimer()
        endBackgroundTask()
    }

    private func beginBackgroundTask() {
        endBackgroundTask()
        backgroundTaskID = UIApplication.shared.beginBackgroundTask(withName: "Install Sheprd over SSH") { [weak self] in
            Task { @MainActor in self?.endBackgroundTask() }
        }
    }

    private func endBackgroundTask() {
        guard backgroundTaskID != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTaskID)
        backgroundTaskID = .invalid
    }

    #if DEBUG
    /// Populates deterministic preview state for simulator screenshots (`-sshInstallStage`).
    func applyPreviewStage(_ stage: String) {
        loaded = true
        targetText = "penso@studio-linux.local"
        authChoice = .privateKey
        enableRelays = true
        selectedAgents = [.claude, .codex]
        recentHosts = ["penso@studio-linux.local", "deploy@prod-box.ts.net"]
        savedKeyMeta = SavedKeyMeta(
            algorithm: "ssh-ed25519",
            publicKeyOpenssh: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockPreviewKeyForSheprdRemote sheprd-ios",
            fingerprintSha256: "SHA256:k9xP2vL8mQ4nR7tW1yZ3bC6dF9gH0jK2lM4nP6qR8sT"
        )
        pendingTrust = nil
        hostKeyMismatch = nil
        snapshot = nil
        installingTarget = nil
        completedComputerName = nil
        errorMessage = nil

        let decoder = JSONDecoder()
        let hostKeyJSON = """
        {"algorithm":"ssh-ed25519","fingerprint_sha256":"SHA256:7fK3mN9pQ2rS5tU8vW1xY4zA6bC9dE2fG5hJ8kL1mN4","public_key_openssh":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHostKeyPreview"}
        """
        switch stage {
        case "verify":
            if let key = try? decoder.decode(SshHostKeyInfo.self, from: Data(hostKeyJSON.utf8)) {
                pendingTrust = PendingHostKeyTrust(
                    target: SshTarget(user: "penso", host: "studio-linux.local", port: 22),
                    hostKey: key
                )
            }
        case "progress":
            let snapJSON = """
            {
              "job_id": "preview-1",
              "phase": "installing",
              "message": "Installing sheprd-remote-control & sheprd-acp…",
              "steps": [
                {"id": "connect", "label": "Connect over SSH", "state": "done"},
                {"id": "preflight", "label": "Inspect host", "state": "done"},
                {"id": "core", "label": "Install herdr-core", "state": "done"},
                {"id": "sheprd", "label": "Install Sheprd daemon", "state": "running"},
                {"id": "agents", "label": "Install coding agents", "state": "pending"},
                {"id": "enroll", "label": "Start & pair this phone", "state": "pending"}
              ],
              "preflight": {
                "os": "linux", "arch": "x86_64", "os_pretty": "Ubuntu 24.04.2 LTS",
                "hostname": "studio-linux", "user": "penso",
                "has_core": false, "has_daemon": false, "has_app": false, "existing_agents": []
              },
              "log_tail": [
                "[preflight] Linux x86_64 (Ubuntu 24.04.2 LTS)",
                "[herdr-core] Verified SHA-256 and installed ~/.local/bin/herdr-core",
                "[sheprd] Downloading latest verified sheprd-remote-control + sheprd-acp..."
              ]
            }
            """
            installingTarget = "penso@studio-linux.local"
            elapsedSeconds = 18
            snapshot = try? decoder.decode(SshInstallSnapshot.self, from: Data(snapJSON.utf8))
        default:
            break
        }
    }
    #endif
}
