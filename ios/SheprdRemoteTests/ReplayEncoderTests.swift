@preconcurrency import AVFoundation
import SheprdRemoteCore
import XCTest
@testable import SheprdRemote

final class ReplayEncoderTests: XCTestCase {
    @MainActor
    func testVideoHoldsTheResultForThreeSeconds() async throws {
        let summary = try XCTUnwrap(DemoData.youSummary(of: DemoData.studio.device, range: .month))
        let url = try await ReplayEncoder.movie(summary) { _ in }
        defer { try? FileManager.default.removeItem(at: url) }
        let asset = AVURLAsset(url: url)
        let duration = try await asset.load(.duration)
        XCTAssertEqual(duration.seconds, 6, accuracy: 0.07)
        let tracks = try await asset.loadTracks(withMediaType: .video)
        let track = try XCTUnwrap(tracks.first)
        let size = try await track.load(.naturalSize)
        XCTAssertEqual(size, CGSize(width: 720, height: 1280))
    }
}
