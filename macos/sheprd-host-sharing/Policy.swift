import Foundation

/// The owner creates grants locally. Neither the caller's MCP name nor any
/// request parameter participates in a permission decision.
struct Grant: Identifiable {
    let id: String
    let label: String
    enum Approval: String, CaseIterable {
        case ask = "Ask every session"
        case hour = "Trust for one hour"
        case permanent = "Until revoked"
    }
    let approval: Approval
    let control: Bool
    var saved: Bool { approval == .permanent }

    static func validLabel(_ label: String) -> Bool {
        !label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
        label.count <= 32 && label.utf8.count <= 128 &&
        !label.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
    }

    var bridgeScope: String {
        if saved { return (control ? "control:" : "view:") + id }
        return (control ? "temporary-control:" : "temporary-view:") + id
    }
}

struct Principal: Equatable {
    let token: String
    let session: String
}

struct SharingPolicy {
    enum Decision: String { case active, pending, denied, busy }
    private(set) var grants: [String: Grant] = [:]
    private(set) var active: Principal?
    private(set) var pending: Principal?
    // Fresh for every request, even if the same MCP session asks again.
    private(set) var requestID = UUID()

    func phoneSession(now: TimeInterval) -> [String: Any]? {
        guard running, !needsExpiry(now: now), let who = active ?? pending,
              let grant = grants[who.token] else { return nil }
        return ["id": requestID.uuidString, "label": grant.label,
                "control": grant.control, "active": active != nil]
    }

    func canWatch(_ id: UUID, now: TimeInterval) -> Bool {
        running && id == requestID && active != nil && !needsExpiry(now: now)
    }

    mutating func review(_ id: UUID, allow: Bool, now: TimeInterval) -> Principal? {
        guard id == requestID, let who = pending, !needsExpiry(now: now) else { return nil }
        decide(who, allow: allow, now: now)
        return who
    }

    private var pendingUntil: TimeInterval = 0
    private var idleUntil: TimeInterval = 0
    private var temporaryUntil: TimeInterval = .infinity
    var hasSaved: Bool { grants.values.contains(where: \.saved) }
    private(set) var running = false

    mutating func add(_ grant: Grant) {
        guard !running, grants.count < 8, !grant.id.isEmpty, grants[grant.id] == nil else { return }
        grants[grant.id] = grant
    }

    mutating func begin(now: TimeInterval) {
        guard !running, !grants.isEmpty else { return }
        temporaryUntil = now + 3600
        running = true
    }

    // Stopping never auto-resumes a session. Saved keys can be used again
    // only after the owner explicitly starts a new sharing window.
    mutating func stop() {
        let saved = grants.filter { $0.value.saved }
        self = SharingPolicy()
        grants = saved
    }

    mutating func revoke(_ id: String) {
        grants.removeValue(forKey: id)
        if pending?.token == id { pending = nil }
        if active?.token == id { active = nil }
        if grants.isEmpty { running = false }
    }

    func needsExpiry(now: TimeInterval) -> Bool {
        running && (now >= temporaryUntil || (pending != nil && now >= pendingUntil)
                    || (active != nil && now >= idleUntil))
    }

    mutating func expire(now: TimeInterval) {
        guard running else { return }
        if now >= temporaryUntil {
            temporaryUntil = .infinity
            for grant in grants.values where !grant.saved { revoke(grant.id) }
        }
        if now >= pendingUntil { pending = nil }
        if now >= idleUntil { active = nil }
    }

    mutating func request(_ who: Principal, now: TimeInterval) -> Decision {
        expire(now: now)
        guard running, let grant = grants[who.token], !who.session.isEmpty else { return .denied }
        if let active { return active == who ? .active : .busy }
        if let pending { return pending == who ? .pending : .busy }
        requestID = UUID()
        if grant.approval != .ask {
            active = who
            idleUntil = now + 300
            return .active
        }
        pending = who
        pendingUntil = now + 60
        return .pending
    }

    mutating func decide(_ who: Principal, allow: Bool, now: TimeInterval) {
        expire(now: now)
        guard running, pending == who, active == nil, grants[who.token] != nil else { return }
        pending = nil
        if allow {
            active = who
            idleUntil = now + 300
        } else {
            // A denied agent cannot bring back the prompt by polling.
            revoke(who.token)
        }
    }

    mutating func release(_ who: Principal) {
        if active == who { active = nil }
        if pending == who { pending = nil }
    }

    mutating func authorize(_ who: Principal, input: Bool, now: TimeInterval) -> Bool {
        expire(now: now)
        guard running, active == who, let grant = grants[who.token],
              !input || grant.control else { return false }
        idleUntil = now + 300
        return true
    }
}
