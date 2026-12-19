import Foundation
import Network
import Observation

/// Local network SSH host discovered over Bonjour (`_ssh._tcp`).
struct DiscoveredSshHost: Identifiable, Equatable, Hashable {
    let id: String
    let name: String
    let host: String
    let port: UInt16
}

/// Browses `_ssh._tcp` on the local network while the SSH installer sheet is open
/// so tapping a discovered computer prefills its hostname and port.
@MainActor
@Observable
final class SshHostDiscovery {
    private(set) var hosts: [DiscoveredSshHost] = []
    private(set) var scanning = false

    @ObservationIgnored private var browser: NWBrowser?

    func start() {
        guard browser == nil else { return }
        scanning = true
        let params = NWParameters()
        params.includePeerToPeer = true
        let next = NWBrowser(for: .bonjour(type: "_ssh._tcp", domain: nil), using: params)
        next.browseResultsChangedHandler = { [weak self] results, _ in
            let parsed: [DiscoveredSshHost] = results.compactMap { result in
                guard case let .service(name, _, domain, _) = result.endpoint else { return nil }
                let cleanDomain = domain.trimmingCharacters(in: CharacterSet(charactersIn: "."))
                let fqdn = cleanDomain.isEmpty || cleanDomain == "local"
                    ? "\(name.replacingOccurrences(of: " ", with: "-")).local"
                    : "\(name).\(cleanDomain)"
                return DiscoveredSshHost(id: "\(name)|\(domain)", name: name, host: fqdn, port: 22)
            }
            .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
            Task { @MainActor [weak self] in
                self?.hosts = parsed
            }
        }
        next.stateUpdateHandler = { [weak self] state in
            Task { @MainActor [weak self] in
                switch state {
                case .ready: self?.scanning = true
                case .failed, .cancelled: self?.scanning = false
                default: break
                }
            }
        }
        next.start(queue: .main)
        browser = next
    }

    func stop() {
        browser?.cancel()
        browser = nil
        scanning = false
    }
}
