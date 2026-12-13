import Foundation
import Observation
import SheprdFleetLog

/// One clip follows the checked JPEGs of one viewer. Releasing the producer
/// closes its stream. The writer drains a bounded tail away from the UI.
@MainActor
@Observable
final class StreamRecording {
    private struct Picture: Sendable {
        let jpeg: Data
        let width: Int
        let height: Int
        let params: (width: Int, quality: Int)
    }

    private struct Sample: Sendable {
        let tick: Int
        let picture: Picture?
    }

    private var latest: Picture?
    private var started = TimeInterval.zero
    private var producer: AsyncStream<Sample>.Continuation?
    private var deadline: Task<Void, Never>?
    private(set) var saving = false
    private(set) var saved: [URL] = []

    private nonisolated static var folder: URL {
        URL.documentsDirectory.appending(path: "Recordings", directoryHint: .isDirectory)
    }

    // Viewer close can finish a clip after its share button has disappeared.
    // Recover those clips the next time a live screen opens.
    func refresh() async {
        let videos = await Task.detached(priority: .utility) {
            let files = try? FileManager.default.contentsOfDirectory(
                at: Self.folder, includingPropertiesForKeys: nil, options: .skipsHiddenFiles
            )
            return (files ?? []).filter { $0.pathExtension == "mp4" }.sorted { $0.lastPathComponent > $1.lastPathComponent }
        }.value
        saved = videos
    }

    private(set) var failed = false
    var active: Bool { producer != nil }
    var ready: Bool { latest != nil && !saving }
    var request: (width: Int, quality: Int)? { active ? latest?.params : nil }

    private var tick: Int {
        min(216000, Int(((ProcessInfo.processInfo.systemUptime - started) * 60).rounded()))
    }

    func accept(_ data: Data, width: Int, height: Int, params: (width: Int, quality: Int)) {
        if active && (latest?.width != width || latest?.height != height || tick >= 216000) { stop() }
        latest = Picture(jpeg: data, width: width, height: height, params: params)
        producer?.yield(Sample(tick: tick, picture: latest))
    }

    func reset() {
        stop()
        latest = nil
    }

    func stop() {
        guard let producer else { return }
        saving = true
        self.producer = nil
        deadline?.cancel()
        producer.yield(Sample(tick: tick, picture: nil))
        producer.finish()
    }

    func toggle() {
        if active { stop(); return }
        guard let first = latest, !saving else { return }
        let (stream, input) = AsyncStream<Sample>.makeStream(bufferingPolicy: .bufferingNewest(3))
        producer = input
        failed = false
        started = ProcessInfo.processInfo.systemUptime
        deadline = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(3600)) } catch { return }
            self?.stop()
        }
        let writer = Task.detached(priority: .utility) {
            try await Self.write(first, stream: stream)
        }
        Task {
            do {
                _ = try await writer.value
                await refresh()
            } catch {
                failed = true
            }
            deadline?.cancel()
            producer?.finish()
            producer = nil
            saving = false
        }
    }

    private nonisolated static func write(_ first: Picture, stream: AsyncStream<Sample>) async throws -> URL {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let name = "Sheprd-\(Int(Date().timeIntervalSince1970))-\(UUID().uuidString)"
        let destination = folder.appending(path: name + ".mp4")
        let pending = folder.appending(path: "." + name)
        try Data(count: 40).write(to: pending, options: .withoutOverwriting)
        defer { try? FileManager.default.removeItem(at: pending) }
        let file = try FileHandle(forWritingTo: pending)
        defer { try? file.close() }
        try file.seek(toOffset: 40)
        try file.write(contentsOf: first.jpeg)
        var samples = [[0, first.jpeg.count]]
        var end = 1
        var last = 0
        for await sample in stream {
            end = sample.tick
            guard let picture = sample.picture, end < 216000 else { break }
            guard end > last else { continue }
            try file.write(contentsOf: picture.jpeg)
            samples.append([end, picture.jpeg.count])
            last = end
            if samples.count >= 36000 { break }
        }
        try RecordingIndex.finish(file, width: first.width, height: first.height, end: end, samples: samples)
        try file.synchronize()
        try FileManager.default.moveItem(at: pending, to: destination)
        return destination
    }
}
