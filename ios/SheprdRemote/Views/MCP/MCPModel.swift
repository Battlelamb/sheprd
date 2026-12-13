import Foundation
import Observation

struct MCPPolicy: Codable, Sendable {
    var folders: [String: Bool] = [:]
    var future = true
    var separate = false
}

struct MCPServer: Decodable, Identifiable, Sendable {
    let id, name: String
    let enabled, approved, shared: Bool
    let signed: Bool?
    // Only the original endpoint has version and authentication.
    let version, revision, auth, home: String?
    let authentication, borrowed, command: Bool?
    let agents, tools, peers: [String]?
    let policy: MCPPolicy?

    var requiresAuth: Bool { authentication ?? (auth != "none") }
    var attention: Bool { !approved || (enabled && requiresAuth && signed != true) }
    var status: String {
        if !approved { return "Review on computer" }
        if !enabled { return "Disabled" }
        if !requiresAuth { return "Enabled" }
        if signed == nil { return "Unlock credential store" }
        if signed == true { return "Signed in" }
        if borrowed == true { return "Waiting for \(home ?? "sign-in home")" }
        return shared && version != nil ? "Check sign-in on computer" : "Sign-in required"
    }
}

struct MCPOverview: Decodable, Sendable {
    struct Inventory: Decodable, Sendable {
        let revision, agent: String
        let folder: String?
        let tools: [String]
        let partial: Bool
    }
    struct Preset: Decodable, Sendable {
        let name, url: String
        let installed: String?
    }
    let schema: Int
    let pending: MCPReceipt?
    let features, unsupported: [String]
    let online, sync: Bool
    let sync_revision: String
    let folders, agents: [String: String]
    let inventory: [Inventory]
    let servers: [MCPServer]
    let catalogue: [Preset]

    func connection(_ server: MCPServer) -> String {
        guard online, !server.attention, server.enabled else { return server.status }
        let sessions = inventory.filter { $0.revision == server.revision }
        guard !sessions.isEmpty else { return server.status + " · No cached session" }
        let count = Set(sessions.flatMap(\.tools)).count
        let suffix = sessions.contains(where: { $0.partial }) ? "+" : ""
        return server.status + " · \(count)\(suffix) cached tools"
    }

    func tools(_ server: MCPServer, agent: String, folder: String) -> [String] {
        guard online, server.approved, server.enabled, !unsupported.contains(agent),
              !server.requiresAuth || server.signed == true,
              let rules = server.policy, rules.folders[folder] ?? rules.future,
              let allowed = server.agents, allowed.isEmpty || allowed.contains(agent)
        else { return [] }
        let matches = inventory.filter {
            $0.revision == server.revision && ($0.agent.isEmpty || $0.agent == agent)
                && ($0.folder == nil || $0.folder == folder)
        }
        return Set(matches.flatMap(\.tools)).sorted()
    }
}

struct MCPCandidate: Decodable, Identifiable, Sendable {
    let id, name, source: String
    let command: Bool
}

struct MCPDraft: Encodable, Sendable {
    var name = ""
    var url, command, header, client_id: String?
    var args: [String] = []
    var secret_env: [String] = []
    var workspace = false
    var auth = "oauth"
    var agents: [String] = []
    var tools: [String] = []
}

struct MCPRequest: Encodable, Sendable {
    let op: String
    var id, revision, action: String?
    var enabled, cancel: Bool?
    var agents, tools, ids: [String]?
    var policy: MCPPolicy?
    var server: MCPDraft?
}

struct MCPReceipt: Decodable, Sendable {
    let stage: String
    let id: String?
    let count: Int?
}

private struct BasicChange: Encodable, Sendable {
    let id, version: String
    let enabled: Bool?
    let forget: Bool
}

@MainActor @Observable
final class MCPModel {
    let device, name: String
    private let fleet: Fleet
    private let route = "/api/v2/mcp"
    private(set) var snapshot: MCPOverview?
    private var basic: [MCPServer]?
    private(set) var candidates: [MCPCandidate]?
    private(set) var pending: MCPReceipt?
    private(set) var busy: String?
    private(set) var started = Date()
    private(set) var stale = false
    private(set) var problem: String?
    var message: String?
    var rows: [MCPServer] { snapshot?.servers ?? basic ?? [] }
    var legacy: Bool { basic != nil }
    var online: Bool {
        fleet.machines.contains { $0.id == device && Fleet.isOnline($0.status) }
    }
    var locked: Bool { busy != nil || !online || stale || pending != nil }
    func supports(_ feature: String) -> Bool {
        snapshot?.features.contains(feature) ?? (legacy && ["enable", "forget"].contains(feature))
    }

    init(device: String, name: String, fleet: Fleet) {
        self.device = device
        self.name = name
        self.fleet = fleet
    }

    private func perform(_ title: String, _ work: @escaping @MainActor () async throws -> Void) {
        guard busy == nil else { return }
        started = Date()
        busy = title
        problem = nil
        message = nil
        Task {
            defer { busy = nil }
            do {
                try await work()
            } catch RemoteError.status(404, _) {
                stale = true
                problem = "MCP unavailable. Check the Sheprd version on \(name)."
            } catch RemoteError.status(_, let detail) {
                stale = true
                problem = detail + " Refresh before trying again."
            } catch {
                stale = true
                problem = "Couldn’t confirm the result on \(name). Refresh before trying again."
            }
        }
    }

    private func read() async throws {
        let path = route
        do {
            let data: MCPOverview = try await fleet.call(device) { client, token in
                try await client.send("GET", path + "/manage", bearer: token)
            }
            guard data.schema == 1 else { throw RemoteError.status(404, "") }
            snapshot = data
            pending = data.pending
            basic = nil
        } catch RemoteError.status(404, _) {
            let rows: [MCPServer] = try await fleet.call(device) { client, token in
                try await client.send("GET", path, bearer: token)
            }
            snapshot = nil
            pending = nil
            basic = rows
        }
        stale = false
    }

    func refresh() {
        guard online else { return }
        perform("Reading servers") { try await self.read() }
    }

    func discover() {
        guard supports("import"), !locked else { return }
        let path = route + "/imports"
        perform("Reading Claude and Codex configurations") {
            self.candidates = try await self.fleet.call(self.device) { client, token in
                try await client.send("GET", path, bearer: token)
            }
        }
    }

    func change(_ row: MCPServer, enabled: Bool?) {
        if let version = row.version {
            guard !locked, row.approved else { return }
            let change = BasicChange(id: row.id, version: version, enabled: enabled, forget: enabled == nil)
            let path = route
            perform("Updating \(row.name)") {
                self.basic = try await self.fleet.call(self.device) { client, token in
                    try await client.send("POST", path, body: change, bearer: token)
                }
            }
        } else {
            submit(MCPRequest(op: enabled == nil ? "forget" : "set", id: row.id,
                              revision: row.revision, enabled: enabled))
        }
    }

    func submit(_ request: MCPRequest) {
        guard !locked else { return }
        perform(request.op == "test" ? "Connecting and listing tools" : "Sending to \(name)") {
            try await self.send(request)
        }
    }

    func check(cancel: Bool = false) {
        guard let id = pending?.id, online, busy == nil else { return }
        perform(cancel ? "Cancelling request" : "Checking review") {
            try await self.send(MCPRequest(op: "status", id: id, cancel: cancel))
        }
    }

    private func send(_ request: MCPRequest) async throws {
        let path = route + "/manage"
        let receipt: MCPReceipt
        do {
            receipt = try await fleet.call(device) { client, token in
                try await client.send("POST", path, body: request, bearer: token, timeout: 40)
            }
        } catch RemoteError.status(400, let detail) where request.op == "status" {
            pending = nil
            throw RemoteError.status(400, detail)
        }
        switch receipt.stage {
        case "pending", "working", "browser":
            pending = receipt
            return
        case "completed":
            message = receipt.count.map { "Connection successful · \($0) tools" } ?? "Saved on \(name)"
        case "declined": message = "Request declined on \(name)"
        case "cancelled": message = "Request cancelled"
        default: message = "Request failed. Check Settings → MCP on \(name)."
        }
        pending = nil
        try await read()
    }
}
