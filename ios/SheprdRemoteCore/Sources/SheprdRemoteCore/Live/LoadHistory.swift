import Foundation

/// A computer's busy CPU and memory peaks over a range, as
/// `GET /api/v2/load/history` answers them
/// (`crates/sheprd-remote-control/src/load/history.rs`). Each step holds the
/// busiest half hour in it, its 95th percentile share, or nil where the
/// computer kept no samples; older computers answer 404.
public struct LoadHistory: Decodable, Hashable, Sendable {
    /// How far back a chart reaches; the computer sizes the steps so a
    /// range holds 48 at most.
    public enum Range: String, CaseIterable, Identifiable, Sendable {
        case day = "24h"
        case week = "7d"
        case month = "30d"
        case quarter = "90d"

        public var id: String { rawValue }
    }

    public var stepMinutes: Int
    /// When the last step ends.
    public var endMs: Int64
    public var cpu: [Int?]
    public var memory: [Int?]

    enum CodingKeys: String, CodingKey {
        case cpu, memory
        case stepMinutes = "step_minutes"
        case endMs = "end_ms"
    }

    public init(stepMinutes: Int, endMs: Int64, cpu: [Int?], memory: [Int?]) {
        self.stepMinutes = stepMinutes
        self.endMs = endMs
        self.cpu = cpu
        self.memory = memory
    }

    /// When the first step starts.
    public var start: Date {
        Date(timeIntervalSince1970: TimeInterval(endMs) / 1000 - TimeInterval(stepMinutes * 60 * max(cpu.count, 1)))
    }

    /// The busiest step's share, nil when no step has one.
    public static func peak(_ values: [Int?]) -> Int? { values.compactMap(\.self).max() }

    /// One computer's load history with optional hardware capacity weights
    /// (`cores` for CPU, `memoryBytes` for memory) used when combining a fleet.
    public struct Source: Hashable, Sendable {
        public var history: LoadHistory
        public var cores: Int?
        public var memoryBytes: Int64?

        public init(history: LoadHistory, cores: Int? = nil, memoryBytes: Int64? = nil) {
            self.history = history
            self.cores = cores
            self.memoryBytes = memoryBytes
        }
    }

    /// Combines multiple computers' histories into a fleet-wide series,
    /// aligning steps by timestamp and weighting by cores/memory when every
    /// participating computer reports that capacity (otherwise averaging
    /// equally). Steps where no computer reported a sample remain `nil`.
    public static func combine(_ sources: [Source]) -> LoadHistory? {
        guard let first = sources.first(where: {
            $0.history.stepMinutes > 0 && (!$0.history.cpu.isEmpty || !$0.history.memory.isEmpty)
        }) else {
            return nil
        }
        let stepMinutes = first.history.stepMinutes
        let (stepMs, overflow) = Int64(stepMinutes).multipliedReportingOverflow(by: 60_000)
        guard !overflow, stepMs > 0 else { return nil }

        let matching = sources.filter {
            $0.history.stepMinutes == stepMinutes && (!$0.history.cpu.isEmpty || !$0.history.memory.isEmpty)
        }
        guard let endMs = matching.map(\.history.endMs).max() else { return nil }
        let count = matching.map { max($0.history.cpu.count, $0.history.memory.count) }.max() ?? 0
        guard count > 0 else { return nil }

        let endBucket = endMs / stepMs - 1
        let firstBucket = endBucket - Int64(count - 1)
        let weightCPU = matching.allSatisfy { ($0.cores ?? 0) > 0 }
        let weightMemory = matching.allSatisfy { ($0.memoryBytes ?? 0) > 0 }

        var cpuSum = Array(repeating: 0.0, count: count)
        var cpuWeight = Array(repeating: 0.0, count: count)
        var memSum = Array(repeating: 0.0, count: count)
        var memWeight = Array(repeating: 0.0, count: count)

        for source in matching {
            let sourceEndBucket = source.history.endMs / stepMs - 1
            let cw = weightCPU ? Double(source.cores ?? 1) : 1.0
            let mw = weightMemory ? Double(source.memoryBytes ?? 1) : 1.0

            let cpuValues = source.history.cpu
            for (index, value) in cpuValues.enumerated() {
                guard let value else { continue }
                let bucket = sourceEndBucket - Int64(cpuValues.count - 1 - index)
                guard bucket >= firstBucket, bucket <= endBucket else { continue }
                let slot = Int(bucket - firstBucket)
                cpuSum[slot] += Double(min(max(value, 0), 100)) * cw
                cpuWeight[slot] += cw
            }

            let memValues = source.history.memory
            for (index, value) in memValues.enumerated() {
                guard let value else { continue }
                let bucket = sourceEndBucket - Int64(memValues.count - 1 - index)
                guard bucket >= firstBucket, bucket <= endBucket else { continue }
                let slot = Int(bucket - firstBucket)
                memSum[slot] += Double(min(max(value, 0), 100)) * mw
                memWeight[slot] += mw
            }
        }

        let cpu: [Int?] = (0..<count).map { slot in
            guard cpuWeight[slot] > 0 else { return nil }
            return min(max(Int((cpuSum[slot] / cpuWeight[slot]).rounded()), 0), 100)
        }
        let memory: [Int?] = (0..<count).map { slot in
            guard memWeight[slot] > 0 else { return nil }
            return min(max(Int((memSum[slot] / memWeight[slot]).rounded()), 0), 100)
        }
        return LoadHistory(stepMinutes: stepMinutes, endMs: endMs, cpu: cpu, memory: memory)
    }

    /// What one bar covers, such as "A bar per 4 hours".
    public var stepText: String { "A bar per \(stepUnit)" }

    public var stepUnit: String {
        let unit: String
        switch stepMinutes {
        case let minutes where minutes % 1440 == 0:
            unit = minutes == 1440 ? "day" : "\(minutes / 1440) days"
        case let minutes where minutes % 60 == 0:
            unit = minutes == 60 ? "hour" : "\(minutes / 60) hours"
        case let minutes:
            unit = "\(minutes) minutes"
        }
        return unit
    }

    /// Hardware guidance always uses recent daily peaks, even when the chart shows a single day.
    public var hardwareAdvice: String {
        let recent = zip(cpu.suffix(14), memory.suffix(14)).compactMap { pair -> (Int, Int)? in
            guard let processor = pair.0, let ram = pair.1,
                  (0...100).contains(processor), (0...100).contains(ram) else { return nil }
            return (processor, ram)
        }
        guard stepMinutes == 1440, cpu.count == memory.count, recent.count >= 3 else {
            return "Collecting data · need 3 recorded days in the last 14."
        }
        let processor = recent.reduce(0) { $0 + $1.0 }
        let ram = recent.reduce(0) { $0 + $1.1 }
        let memoryFirst = ram >= 85 * recent.count || (processor < 80 * recent.count && ram >= processor)
        let resource = memoryFirst ? "Memory" : "CPU"
        let average = (memoryFirst ? ram : processor) / recent.count
        let reason = "\(resource) daily peaks averaged \(average)% over \(recent.count) of the last 14 days."
        if ram >= 85 * recent.count || processor >= 80 * recent.count {
            let values = (memoryFirst ? memory : cpu).suffix(30).compactMap { $0 }
            let hot = values.filter { $0 >= 90 }.count
            let action = memoryFirst ? "Consider more RAM" : "Consider more CPU capacity"
            return "\(action) · \(reason) In the last 30 days, \(hot) of \(values.count) readings hit 90%."
        }
        if average >= 65 { return "Getting tight · \(reason)" }
        return "Room to grow · No upgrade indicated. \(reason)"
    }
}
