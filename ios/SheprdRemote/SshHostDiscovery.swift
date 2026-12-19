import Foundation
import Observation

/// Local network SSH host discovered and resolved over Bonjour (`_ssh._tcp`).
struct DiscoveredSshHost: Identifiable, Equatable, Hashable, Sendable {
    let id: String
    let name: String
    let host: String
    let port: UInt16
}

/// Browses and resolves `_ssh._tcp` services on the local network while the SSH
/// installer sheet is open so tapping a discovered computer fills in its actual
/// advertised hostname and port (instead of guessing `name.local:22`).
@MainActor
@Observable
final class SshHostDiscovery {
    private(set) var hosts: [DiscoveredSshHost] = []
    private(set) var scanning = false

    @ObservationIgnored private var session: BonjourSession?

    func start() {
        guard session == nil else { return }
        scanning = true
        session = BonjourSession(
            onHosts: { [weak self] next in
                Task { @MainActor [weak self] in
                    self?.hosts = next
                }
            },
            onStopped: { [weak self] in
                Task { @MainActor [weak self] in
                    self?.scanning = false
                }
            }
        )
        session?.start()
    }

    func stop() {
        session?.stop()
        session = nil
        scanning = false
    }
}

/// Runs `NetServiceBrowser` + `NetService` resolution on the main run loop and
/// forwards only `Sendable` snapshots back to `SshHostDiscovery`.
private final class BonjourSession: NSObject, NetServiceBrowserDelegate, NetServiceDelegate {
    private let onHosts: @Sendable ([DiscoveredSshHost]) -> Void
    private let onStopped: @Sendable () -> Void
    private var browser: NetServiceBrowser?
    private var resolving: [String: NetService] = [:]
    private var resolved: [String: DiscoveredSshHost] = [:]

    init(
        onHosts: @escaping @Sendable ([DiscoveredSshHost]) -> Void,
        onStopped: @escaping @Sendable () -> Void
    ) {
        self.onHosts = onHosts
        self.onStopped = onStopped
    }

    func start() {
        guard browser == nil else { return }
        let next = NetServiceBrowser()
        next.includesPeerToPeer = true
        next.delegate = self
        next.schedule(in: .main, forMode: .common)
        next.searchForServices(ofType: "_ssh._tcp.", inDomain: "")
        browser = next
    }

    func stop() {
        browser?.stop()
        browser?.delegate = nil
        browser = nil
        for service in resolving.values {
            service.stop()
            service.delegate = nil
        }
        resolving.removeAll()
        resolved.removeAll()
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        let key = serviceKey(service)
        resolving[key]?.stop()
        resolving[key] = service
        service.delegate = self
        service.schedule(in: .main, forMode: .common)
        service.resolve(withTimeout: 5.0)
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {
        let key = serviceKey(service)
        resolving.removeValue(forKey: key)?.stop()
        resolved.removeValue(forKey: key)
        publishHosts()
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didNotSearch errorDict: [String: NSNumber]) {
        onStopped()
    }

    func netServiceBrowserDidStopSearch(_ browser: NetServiceBrowser) {
        onStopped()
    }

    func netServiceDidResolveAddress(_ sender: NetService) {
        let key = serviceKey(sender)
        guard let rawHost = sender.hostName?.trimmingCharacters(in: CharacterSet(charactersIn: ". ")),
              !rawHost.isEmpty,
              sender.port > 0,
              sender.port <= Int(UInt16.max)
        else { return }
        resolved[key] = DiscoveredSshHost(
            id: key,
            name: sender.name,
            host: rawHost,
            port: UInt16(sender.port)
        )
        publishHosts()
    }

    private func serviceKey(_ service: NetService) -> String {
        "\(service.name)|\(service.domain)"
    }

    private func publishHosts() {
        let sorted = resolved.values.sorted {
            $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending
        }
        onHosts(sorted)
    }
}
