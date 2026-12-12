import Foundation

struct AutomationInventory: Decodable, Sendable {
    let scripts: [AutomationScript]
    let targets: [Target]
    let repos: [String]
    let running, paused: Bool
    let today, limit, agents: Int

    struct Target: Decodable, Sendable, Identifiable {
        let id, workspace, repo, label, cwd: String
        let branch: String?
        let chats: [AutomationConversation]?
    }

    func spaces(for script: AutomationScript) -> [Target] {
        targets.filter { script.repo == nil || script.repo == $0.repo }
    }

    var ready: Bool { running && !paused }
}

struct AutomationScript: Decodable, Identifiable, Sendable {
    let id, name, state, hash: String
    let repo, reason, plan, source: String?
    let template, destinationTemplate: AutomationDraft?
    var form: AutomationDraft? { destinationTemplate ?? template }
    let binding: AutomationBinding?
    let verified: Bool?
    let running, tokens: Int?
    let caps: Caps?
    let triggers: [Trigger]
    let last: AutomationRun?
    let runs: [AutomationRun]?

    struct Caps: Decodable, Sendable {
        let agents_per_run, tokens_per_day, wall_time_seconds: Int
    }

    struct Trigger: Decodable, Sendable, Identifiable {
        let index: Int
        let name, title, for_each: String?
        let schedule, zone: String
        let next: Int?
        let batch: Bool?
        var id: Int { index }
        var label: String {
            [title ?? name, schedule, zone.isEmpty ? nil : zone].compactMap { $0 }.joined(separator: " · ")
        }
        var supportsRun: Bool { for_each == nil || for_each == "space" }
    }

    var status: String {
        if running != nil { return "Running" }
        switch state {
        case "active": return binding?.watch != nil ? "Watching" : last?.state.capitalized ?? "Active"
        case "awaiting-approval": return "Needs approval"
        default: return state.capitalized
        }
    }

    var next: Int? { triggers.compactMap(\.next).min() }
    var canRun: Bool { state == "active" && running == nil && plan != nil && verified == true }
}

struct AutomationRun: Decodable, Identifiable, Sendable {
    let id, started: Int
    let state, reason: String
    let step, finished, tokens: Int?
    let detail, trigger: String?
    var date: Date { Date(timeIntervalSince1970: TimeInterval(started)) }
}

/// A successful submission acknowledges queueing. Only a newer manual run
/// changes that state. Keep the baseline across reconnects and pull-to-refresh.
struct PendingAutomationRun {
    let previous: Int
    var remaining = 10
    var waiting: Bool { remaining > 0 }

    func afterRefresh(_ runs: [AutomationRun]) -> Self? {
        if runs.contains(where: { $0.id > previous && $0.reason == "manual" }) { return nil }
        return Self(previous: previous, remaining: max(remaining - 1, 0))
    }
}

struct AutomationRecord: Decodable, Sendable {
    let run: AutomationRun
    let steps: [Step]
    struct Step: Decodable, Sendable, Identifiable {
        let position: Int
        let summary, state, log: String
        let exit: Int?
        let agent: Agent?
        let had_agent: Bool?
        var id: Int { position }
    }
    struct Agent: Decodable, Sendable {
        let pane, workspace: String
        let chat: Bool
    }
}

struct AutomationDraft: Codable, Equatable, Sendable {
    var repo, name: String
    var base, source: String?
    var task = ""
    var agent = "notify"
    var kind = "at"
    var value = "09:00"
    var days = "weekdays"
    var zone = ""
    var reuse = false
    var binding: AutomationBinding?

    static let triggers = ["manual", "at", "every", "cron", "commit", "push", "pr"]
    static let events = ["ci_failed", "check_failed", "ci_passed", "changes_requested", "approved", "conflicts"]
    static func initial(_ kind: String) -> String {
        switch kind {
        case "at": "09:00"
        case "every": "6h"
        case "cron": "0 9 * * 1-5"
        case "commit", "push": "90s"
        case "pr": "ci_failed"
        default: ""
        }
    }

    var authorPrompt: String {
        """
        Draft a Sheprd automation using the herdr-automations skill. Reply only with the complete Luau source in one code block. Do not write files, register, approve, or run anything. Include caps. The host will check the plan separately.
        \(task)
        """
    }
}

struct AutomationRequest: Encodable, Sendable {
    var action: String
    var script, hash: String?
    var trigger: Int?
    var target: String?
    var run: Int?
    var draft: AutomationDraft?
    var reviewed: String?
}

struct AutomationIntent: Encodable, Sendable, Identifiable {
    let id = UUID()
    let request: AutomationRequest
}

struct AutomationAnswer: Decodable, Sendable {
    let message, source, plan, reviewed, hash: String?
}

struct AutomationWatch: Codable, Equatable, Sendable {
    let slug: String
    let number: UInt64
    var checks = true
    var reviews = true
    var conflicts = true
    var merged = true
    var selected: Bool { checks || reviews || conflicts || merged }
}

struct AutomationBinding: Codable, Equatable, Sendable {
    let workspace, cwd, branch: String
    var chat: String?
    var watch: AutomationWatch?
}

struct AutomationConversation: Decodable, Identifiable, Sendable {
    let id, pane, agent, label: String
    var description: String { "\(label.isEmpty ? agent : label) · \(pane)" }
}

extension AutomationInventory.Target {
    func destination(chat: String? = nil, watch: AutomationWatch? = nil) -> AutomationBinding? {
        guard let branch, !branch.isEmpty else { return nil }
        return AutomationBinding(workspace: workspace, cwd: cwd, branch: branch, chat: chat, watch: watch)
    }
}

extension AutomationInventory {
    func watchDraft(pane: String, watch: AutomationWatch) -> AutomationDraft? {
        let found = targets.filter { $0.chats?.contains { $0.pane == pane } == true }
        guard found.count == 1, let target = found.first,
              let matches = target.chats?.filter({ $0.pane == pane }), matches.count == 1,
              let chat = matches.first,
              let binding = target.destination(chat: chat.id, watch: watch)
        else { return nil }
        return AutomationDraft(repo: target.repo, name: "watch-\(chat.id.prefix(16))-\(watch.number)",
            task: "Summarize this update and wait for me. Do not edit, push, publish or merge.",
            agent: chat.agent, kind: "every", value: "1m", binding: binding)
    }
}
