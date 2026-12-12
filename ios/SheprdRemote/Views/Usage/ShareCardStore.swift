import SheprdRemoteCore
import UIKit

/// The You and cost share cards.
@MainActor
enum ShareCards {
    static let you = ShareCardStore<YouCardDesign>()
    static let cost = ShareCardStore<CostCardDesign>()
}

/// Cards drawn on this device, per source and design, each with the
/// summary JSON it drew, so the design picker shows a card read a moment
/// ago at once and never one of other numbers. Bounded: the oldest cards go
/// once it holds more than `limit`.
@MainActor
@Observable
final class ShareCardStore<Design: ShareCardDesign> {
    struct Key: Hashable {
        /// The selected computer or group, machine filter, and range.
        var source: String
        var design: Design
    }

    typealias Fetch = @MainActor (_ design: Design) async throws -> Data

    /// The most cards kept.
    static var limit: Int { 12 }

    private(set) var phases: [Key: CardPreviewPhase] = [:]
    /// The summary JSON each ready card drew.
    private var drawnFrom: [Key: Data] = [:]
    private var readAt: [Key: Date] = [:]

    /// Where `key`'s card of `body` stands; a card of other numbers is not it.
    func phase(_ key: Key, body: Data?) -> CardPreviewPhase {
        guard let phase = phases[key] else { return .loading }
        if phase.image != nil, body == nil || drawnFrom[key] != body { return .loading }
        return phase
    }

    /// Whether `key` is being read.
    func isLoading(_ key: Key) -> Bool {
        if case .loading? = phases[key] { return true }
        return false
    }

    /// Render the selected snapshot once per design.
    func load(_ key: Key, body: Data, fetch: Fetch) async {
        if isLoading(key) { return }
        if phases[key]?.image != nil, drawnFrom[key] == body { return }
        phases[key] = .loading
        do {
            let data = try await fetch(key.design)
            guard let image = await Self.decode(data) else {
                phases[key] = .failed("The card could not be read.")
                return
            }
            phases[key] = .ready(image, png: data)
            drawnFrom[key] = body
            readAt[key] = .now
            trim()
        } catch is CancellationError {
            phases[key] = nil
        } catch let error as URLError where error.code == .cancelled {
            phases[key] = nil
        } catch {
            phases[key] = .failed("Could not make the card: \(error.localizedDescription)")
        }
    }

    private func trim() {
        guard readAt.count > Self.limit else { return }
        for (key, _) in readAt.sorted(by: { $0.value < $1.value }).prefix(readAt.count - Self.limit) {
            readAt[key] = nil
            drawnFrom[key] = nil
            phases[key] = nil
        }
    }

    /// Decodes the PNG off the main thread, ready to draw.
    private static func decode(_ data: Data) async -> UIImage? {
        await Task.detached(priority: .userInitiated) {
            UIImage(data: data)?.preparingForDisplay()
        }.value
    }
}
