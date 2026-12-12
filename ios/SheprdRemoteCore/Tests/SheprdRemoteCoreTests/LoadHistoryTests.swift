import Foundation
import Testing
@testable import SheprdRemoteCore

/// A computer's busy peaks, as the daemon's Rust tests write them.
struct LoadHistoryTests {
    @Test func decodesTheDaemonsAnswer() throws {
        let history = try JSONDecoder().decode(LoadHistory.self, from: WireTests.fixture("load_history"))
        #expect(history.stepMinutes == 30)
        #expect(history.cpu.count == 48)
        #expect(history.cpu.suffix(4) == [20, nil, 85, 30])
        #expect(history.memory.suffix(4) == [55, nil, 60, 62])
        #expect(LoadHistory.peak(history.cpu) == 85)
        #expect(history.start == Date(timeIntervalSince1970: TimeInterval(history.endMs) / 1000 - 24 * 3600))
        #expect(history.stepText == "A bar per 30 minutes")
    }

    @Test func adviceUsesPairedDailyPeaksAndPrioritizesMemory() {
        func advice(_ cpu: Int, _ ram: Int, days: Int = 3, minutes: Int = 1440) -> String {
            LoadHistory(stepMinutes: minutes, endMs: 0, cpu: Array(repeating: cpu, count: days),
                        memory: Array(repeating: ram, count: days)).hardwareAdvice
        }
        #expect(advice(100, 100, days: 2).hasPrefix("Collecting"))
        #expect(advice(100, 100, minutes: 30).hasPrefix("Collecting"))
        #expect(advice(80, 85).hasPrefix("Consider more RAM"))
        #expect(advice(80, 84).hasPrefix("Consider more CPU capacity"))
        #expect(advice(45, 65).hasPrefix("Getting tight"))
        #expect(advice(64, 40).hasPrefix("Room to grow"))
        let sparse = LoadHistory(stepMinutes: 1440, endMs: 0, cpu: [90, nil, 90, 80], memory: [nil, 90, 90, 90])
        #expect(sparse.hardwareAdvice.hasPrefix("Collecting"))
    }

    @Test func namesEachStep() {
        func text(_ minutes: Int) -> String {
            LoadHistory(stepMinutes: minutes, endMs: 0, cpu: [], memory: []).stepText
        }
        #expect(text(60) == "A bar per hour")
        #expect(text(240) == "A bar per 4 hours")
        #expect(text(1440) == "A bar per day")
        #expect(text(2880) == "A bar per 2 days")
        #expect(LoadHistory.peak([nil, nil]) == nil)
    }

    @Test func theDemoFitsEachRangeWithAGap() throws {
        for range in LoadHistory.Range.allCases {
            let history = try #require(DemoData.loadHistory(of: DemoData.studio.device, range: range))
            #expect(history.cpu.count <= 48)
            #expect(history.cpu.count == history.memory.count)
            #expect(history.cpu.contains(nil))
            #expect(history.cpu.compactMap(\.self).allSatisfy { (0...100).contains($0) })
            #expect(history.memory.compactMap(\.self).allSatisfy { (0...100).contains($0) })
        }
        #expect(DemoData.loadHistory(of: "elsewhere", range: .day) == nil)
    }

    @Test func combineWeightsByCoresAndMemoryWhenKnown() throws {
        let stepMs: Int64 = 30 * 60_000
        let endMs = 100 * stepMs
        let studio = LoadHistory(stepMinutes: 30, endMs: endMs, cpu: [60, 80, nil], memory: [50, 70, nil])
        let laptop = LoadHistory(stepMinutes: 30, endMs: endMs, cpu: [10, 30, nil], memory: [40, 20, nil])

        let combined = try #require(LoadHistory.combine([
            .init(history: studio, cores: 12, memoryBytes: 64),
            .init(history: laptop, cores: 8, memoryBytes: 16),
        ]))

        #expect(combined.stepMinutes == 30)
        #expect(combined.endMs == endMs)
        // CPU: (60*12 + 10*8)/20 = 40, (80*12 + 30*8)/20 = 60, nil
        #expect(combined.cpu == [40, 60, nil])
        // Memory: (50*64 + 40*16)/80 = 48, (70*64 + 20*16)/80 = 60, nil
        #expect(combined.memory == [48, 60, nil])
    }

    @Test func combineFallsBackToUnweightedPerMetricWhenAnyCapacityMissing() throws {
        let stepMs: Int64 = 30 * 60_000
        let endMs = 100 * stepMs
        let a = LoadHistory(stepMinutes: 30, endMs: endMs, cpu: [60, nil], memory: [80, 40])
        let b = LoadHistory(stepMinutes: 30, endMs: endMs, cpu: [20, 40], memory: [20, 40])

        let combined = try #require(LoadHistory.combine([
            .init(history: a, cores: 16, memoryBytes: 128),
            .init(history: b, cores: nil, memoryBytes: 32),
        ]))

        // CPU missing cores on b -> unweighted average: (60+20)/2 = 40, only b -> 40.
        #expect(combined.cpu == [40, 40])
        // Memory has bytes on both -> weighted: (80*128 + 20*32)/160 = 68, (40*128 + 40*32)/160 = 40.
        #expect(combined.memory == [68, 40])
    }

    @Test func combineAlignsShiftedStepBoundaries() throws {
        let stepMs: Int64 = 30 * 60_000
        // newer covers buckets 98, 99, 100; older covers buckets 97, 98, 99.
        let newer = LoadHistory(stepMinutes: 30, endMs: 101 * stepMs, cpu: [20, 40, 80], memory: [30, 50, 70])
        let older = LoadHistory(stepMinutes: 30, endMs: 100 * stepMs, cpu: [99, 60, 80], memory: [99, 50, 90])

        let combined = try #require(LoadHistory.combine([
            .init(history: newer),
            .init(history: older),
        ]))

        #expect(combined.endMs == 101 * stepMs)
        // Bucket 98: (20+60)/2=40; Bucket 99: (40+80)/2=60; Bucket 100: newer only=80.
        #expect(combined.cpu == [40, 60, 80])
        // Bucket 98: (30+50)/2=40; Bucket 99: (50+90)/2=70; Bucket 100: newer only=70.
        #expect(combined.memory == [40, 70, 70])
    }

    @Test func combineHandlesEmptyInvalidAndSingleSource() throws {
        #expect(LoadHistory.combine([]) == nil)
        let empty = LoadHistory(stepMinutes: 30, endMs: 1_800_000, cpu: [], memory: [])
        #expect(LoadHistory.combine([.init(history: empty)]) == nil)

        let single = LoadHistory(stepMinutes: 30, endMs: 1_800_000, cpu: [20, nil, 85, 30], memory: [55, nil, 60, 62])
        #expect(LoadHistory.combine([.init(history: single, cores: 12, memoryBytes: 64)]) == single)
    }
}
