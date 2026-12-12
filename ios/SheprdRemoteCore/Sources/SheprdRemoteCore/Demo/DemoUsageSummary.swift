import Foundation

extension DemoData {
    /// A made-up token usage summary for a demo computer, the same from one
    /// call to the next for the same moment: Studio runs Claude Code, Codex,
    /// and Pi on two machines through the working week, the laptop a little
    /// Claude Code and Gemini. Nil for any other computer.
    public static func usageSummary(
        of device: String,
        range: UsageSummary.Range,
        host: String? = nil,
        now: Date = .now,
        offsetMinutes: Int = 0
    ) -> UsageSummary? {
        guard let fleet = DemoUsageFleet(device: device) else { return nil }
        let machines = fleet.machines
        let hostShare = host.flatMap { id in machines.first { $0.machine.id == id }?.share } ?? 1
        let shownMachines = host.map { id in machines.filter { $0.machine.id == id } } ?? machines

        let hour: Int64 = 3_600_000
        let day = 24 * hour
        let step = range == .day ? hour : day
        let count: Int64 = switch range {
        case .day: 24
        case .week: 7
        case .month: 30
        case .quarter: 90
        }
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        let offset = Int64(offsetMinutes) * 60_000
        let last = floorDiv(nowMs + offset, step) * step - offset
        let since = last - (count - 1) * step

        var series: [UsagePoint] = []
        var byAgent: [String: (tokens: Int64, cost: Double)] = [:]
        var active: Int64 = 0
        for slot in 0..<count {
            let start = since + slot * step
            let index = floorDiv(start + offset, step)
            let weight = range == .day
                ? hourWeight(floorDiv(start + offset, hour) % 24)
                : dayWeight(floorDiv(start + offset, day))
            var point: [UsageAgentPoint] = []
            for (salt, agent) in fleet.agents.enumerated() where weight > 0 {
                let perStep = range == .day ? agent.daily / 10 : agent.daily
                let jitter = 0.55 + 0.9 * noise(index, salt: salt)
                let tokens = Int64(perStep * weight * jitter * hostShare)
                guard tokens > 0 else { continue }
                let cost = (Double(tokens) / 1_000_000 * agent.perMillion * 100).rounded() / 100
                point.append(UsageAgentPoint(agent: agent.key, tokens: tokens, cost: cost))
                byAgent[agent.key, default: (0, 0)].tokens += tokens
                byAgent[agent.key, default: (0, 0)].cost += cost
            }
            if !point.isEmpty { active += 1 }
            series.append(UsagePoint(start: start, agents: point))
        }

        // In the agents' order: a dictionary's varies, and with it the last
        // digit of a sum of fractions.
        let sums = fleet.agents.compactMap { byAgent[$0.key] }
        let processed = sums.reduce(0) { $0 + $1.tokens }
        let cost = sums.reduce(0) { $0 + $1.cost }
        let unpriced = fleet.agents.reduce(Int64(0)) { sum, agent in
            sum + Int64(Double(byAgent[agent.key]?.tokens ?? 0) * agent.unpricedShare)
        }
        let totals = demoTotals(processed: processed, cost: cost, unpriced: unpriced, active: active)
        let previous = demoTotals(
            processed: Int64(Double(processed) * 0.89),
            cost: cost * 0.89,
            unpriced: Int64(Double(unpriced) * 0.89),
            active: max(active - 1, 0)
        )

        let agents = fleet.agents.compactMap { agent -> UsageShare? in
            guard let sum = byAgent[agent.key] else { return nil }
            return UsageShare(key: agent.key, label: agent.key, tokens: sum.tokens, cost: sum.cost)
        }.sorted(by: shareOrder)
        let models = fleet.agents.flatMap { agent -> [UsageShare] in
            guard let sum = byAgent[agent.key] else { return [] }
            let pricedShare = agent.models.filter(\.priced).reduce(0) { $0 + $1.share }
            return agent.models.map { model in
                UsageShare(
                    key: model.key,
                    label: model.key,
                    agent: agent.key,
                    tokens: Int64(Double(sum.tokens) * model.share),
                    cost: model.priced && pricedShare > 0 ? sum.cost * model.share / pricedShare : 0,
                    priced: model.priced
                )
            }
        }.sorted(by: shareOrder)
        let shownShare = shownMachines.reduce(0) { $0 + $1.share }
        let hosts = shownMachines.map { entry in
            let part = shownShare > 0 ? entry.share / shownShare : 0
            return UsageShare(
                key: entry.machine.id,
                label: entry.machine.label,
                tokens: Int64(Double(processed) * part),
                cost: cost * part
            )
        }
        let projects = fleet.projects.map { name, share in
            UsageShare(key: name, label: name, tokens: Int64(Double(processed) * share), cost: cost * share)
        }
        let sessions = fleet.sessions.enumerated().map { offset, session in
            UsageSession(
                id: "demo-session-\(offset)",
                title: session.title,
                agent: session.agent,
                host: shownMachines.first?.machine.label ?? "",
                project: session.project,
                startedAt: nowMs - Int64(offset + 1) * 5 * hour,
                updatedAt: nowMs - Int64(offset) * 3 * hour,
                tokens: Int64(Double(processed) * session.share),
                cost: cost * session.share
            )
        }

        return UsageSummary(
            range: range,
            since: since,
            until: nowMs,
            bucket: range == .day ? .hour : .day,
            totals: totals,
            previous: previous,
            series: series,
            agents: agents,
            models: models,
            hosts: processed > 0 ? hosts : [],
            projects: processed > 0 ? projects : [],
            sessions: processed > 0 ? sessions : [],
            machines: machines.map(\.machine)
        )
    }

    /// Splits demo totals into token types the way real Claude Code use
    /// does: almost all cache reads.
    private static func demoTotals(processed: Int64, cost: Double, unpriced: Int64, active: Int64) -> UsageTotals {
        let input = Int64(Double(processed) * 0.0045)
        let write5m = Int64(Double(processed) * 0.0010)
        let write1h = Int64(Double(processed) * 0.0115)
        let output = Int64(Double(processed) * 0.0028)
        let cacheRead = processed - input - write5m - write1h - output
        let fast = (cost * 0.021 * 100).rounded() / 100
        return UsageTotals(
            tokens: UsageTokens(
                input: input,
                cacheWrite5m: write5m,
                cacheWrite1h: write1h,
                cacheRead: cacheRead,
                output: output,
                reasoning: Int64(Double(output) * 0.12)
            ),
            processed: processed,
            cost: UsageCost(
                input: cost * 0.055,
                cacheWrite: cost * 0.237,
                cacheRead: cost * 0.548,
                output: cost * 0.160
            ),
            fastCost: fast,
            fastPremium: fast / 2,
            cacheSavings: Double(cacheRead) / 1_000_000 * 4.5,
            unpriced: unpriced,
            sessions: active * 19 / 4,
            active: active
        )
    }

    private static func shareOrder(_ lhs: UsageShare, _ rhs: UsageShare) -> Bool {
        if lhs.cost != rhs.cost { return lhs.cost > rhs.cost }
        return lhs.tokens > rhs.tokens
    }

    private static func floorDiv(_ value: Int64, _ divisor: Int64) -> Int64 {
        let quotient = value / divisor
        return value % divisor < 0 ? quotient - 1 : quotient
    }

    /// Busy through the working day, quiet at night.
    private static func hourWeight(_ hour: Int64) -> Double {
        switch hour {
        case 9..<12, 14..<19: 1
        case 12..<14, 19..<23: 0.45
        case 7..<9: 0.2
        default: 0
        }
    }

    /// Weekdays full, weekends light, and a day off now and then.
    private static func dayWeight(_ day: Int64) -> Double {
        // 1970-01-01 was a Thursday; 0 is Sunday.
        let weekday = ((day + 4) % 7 + 7) % 7
        if day % 17 == 5 { return 0 }
        return weekday == 0 || weekday == 6 ? 0.25 : 1
    }

    /// Steady noise in 0..<1 for a bucket and an agent.
    private static func noise(_ index: Int64, salt: Int) -> Double {
        let mixed = UInt64(bitPattern: index &* 7919 &+ Int64(salt) &* 104_729)
        return Double(mixed % 97) / 97
    }
}

/// What a demo computer's usage is made of.
private struct DemoUsageFleet {
    struct Model {
        let key: String
        let share: Double
        var priced = true
    }

    struct Agent {
        let key: String
        /// Tokens on a full day.
        let daily: Double
        /// USD per million processed tokens.
        let perMillion: Double
        let models: [Model]

        var unpricedShare: Double { models.filter { !$0.priced }.reduce(0) { $0 + $1.share } }
    }

    struct Session {
        let title: String?
        let agent: String
        let project: String
        let share: Double
    }

    let agents: [Agent]
    let machines: [(machine: UsageMachine, share: Double)]
    let projects: [(String, Double)]
    let sessions: [Session]

    init?(device: String) {
        switch device {
        case DemoData.studio.device:
            agents = [
                Agent(key: "claude", daily: 11_000_000, perMillion: 0.42, models: [
                    Model(key: "claude-opus-4-5", share: 0.78),
                    Model(key: "claude-sonnet-4-5", share: 0.22),
                ]),
                Agent(key: "codex", daily: 2_400_000, perMillion: 0.31, models: [
                    Model(key: "gpt-5.1-codex", share: 1),
                ]),
                Agent(key: "pi", daily: 900_000, perMillion: 0.55, models: [
                    Model(key: "gpt-5.1", share: 0.6),
                    Model(key: "kimi-k2", share: 0.4, priced: false),
                ]),
            ]
            machines = [
                (UsageMachine(id: "demo-host-studio", label: "studio"), 0.72),
                (UsageMachine(id: "demo-host-build", label: "build-box"), 0.28),
            ]
            projects = [
                ("herdr-gpui", 0.46), ("moonframe", 0.22), ("sheprd-site", 0.14), ("relay", 0.10), ("dotfiles", 0.08),
            ]
            sessions = [
                Session(title: "Fix login redirect loop", agent: "claude", project: "herdr-gpui", share: 0.09),
                Session(title: "Port the usage screen to iOS", agent: "claude", project: "herdr-gpui", share: 0.07),
                Session(title: "Relay reconnect backoff", agent: "codex", project: "relay", share: 0.055),
                Session(title: nil, agent: "claude", project: "moonframe", share: 0.04),
                Session(title: "Landing page copy", agent: "pi", project: "sheprd-site", share: 0.032),
                Session(title: "Bump the toolchain", agent: "codex", project: "dotfiles", share: 0.025),
            ]
        case DemoData.laptop.device:
            agents = [
                Agent(key: "claude", daily: 2_200_000, perMillion: 0.40, models: [
                    Model(key: "claude-sonnet-4-5", share: 1),
                ]),
                Agent(key: "gemini", daily: 700_000, perMillion: 0.30, models: [
                    Model(key: "gemini-2.5-pro", share: 1),
                ]),
            ]
            machines = [(UsageMachine(id: "demo-host-laptop", label: "macbook-air"), 1)]
            projects = [("notes-app", 0.6), ("sheprd-site", 0.4)]
            sessions = [
                Session(title: "Sync conflicts in notes", agent: "claude", project: "notes-app", share: 0.12),
                Session(title: "Blog post draft", agent: "gemini", project: "sheprd-site", share: 0.08),
            ]
        default:
            return nil
        }
    }
}
