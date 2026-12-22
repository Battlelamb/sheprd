import Foundation

/// Temporary keys have a fresh directory each time. Only explicitly
/// permanent keys enter the helper's private, scope-specific stores.
/// All key material is issued, hashed and verified by the Rust broker.
final class Issuer {
    private let saved: URL

    init(saved: URL = URL.applicationSupportDirectory.appendingPathComponent("so.pen.sheprd.host-sharing")) {
        self.saved = saved
    }

    private func path(control: Bool) -> String {
        saved.appendingPathComponent(control ? "control.json" : "view.json").path
    }

    private struct Record: Decodable {
        let id: String
        let label: String
        let revoked: Bool
    }

    func restore() throws -> [Grant] {
        var grants: [Grant] = []
        for control in [false, true] {
            let data = try output(["token", "list", "--tokens", path(control: control), "--json"])
            let records = try JSONDecoder().decode([Record].self, from: data)
            for record in records where !record.revoked {
                guard grants.count < 8, !grants.contains(where: { $0.id == record.id }),
                      record.id.utf8.count == 12, record.id.allSatisfy(\.isHexDigit),
                      Grant.validLabel(record.label)
                else { throw Refusal.failed("Invalid saved key metadata") }
                grants.append(Grant(id: record.id, label: record.label, approval: .permanent, control: control))
            }
        }
        return grants
    }

    func bridge(_ policy: SharingPolicy) throws -> Process {
        let grants = policy.grants.values.map(\.bridgeScope)
        return try process(["host-bridge", store, "--saved", saved.path] + grants)
    }

    private let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    private var store: String { root.appendingPathComponent("grants.json").path }
    func process(_ arguments: [String]) throws -> Process {
        guard let executable = Bundle.main.url(forAuxiliaryExecutable: "sheprd-machine-broker") else {
            throw Refusal.failed("Missing bundled broker")
        }
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        return process
    }

    private func output(_ args: [String]) throws -> Data {
        let child = try process(args)
        let out = Pipe()
        child.standardOutput = out
        try child.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        child.waitUntilExit()
        guard child.terminationStatus == 0 else { throw Refusal.failed("Broker request failed") }
        return data
    }

    func issue(_ label: String, approval: Grant.Approval, control: Bool) throws -> (String, String) {
        guard Grant.validLabel(label) else { throw Refusal.failed("Invalid agent name") }
        let destination = approval == .permanent ? path(control: control) : store
        let data = try output(["token", "create", "--label", label, "--tokens", destination, "--json"])
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let id = object["id"] as? String, let key = object["token"] as? String else {
            throw Refusal.failed("Could not issue a key")
        }
        return (id, key)
    }

    func certificate() throws -> String {
        let data = try output(["host-certificate", saved.path])
        guard let pem = String(data: data, encoding: .utf8),
              pem.hasPrefix("-----BEGIN CERTIFICATE-----"), !pem.contains("PRIVATE KEY")
        else { throw Refusal.failed("Invalid public certificate") }
        return pem
    }

    func phones() throws -> [PairedPhone] {
        try JSONDecoder().decode([PairedPhone].self, from: output(["host-phones"]))
    }

    func revoke(_ grant: Grant) throws {
        let destination = grant.saved ? path(control: grant.control) : store
        _ = try output(["token", "revoke", grant.id, "--tokens", destination])
    }

    deinit { try? FileManager.default.removeItem(at: root) }
}
