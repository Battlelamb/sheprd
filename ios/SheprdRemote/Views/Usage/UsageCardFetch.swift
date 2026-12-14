import Foundation
import SheprdFleetLog
import SheprdRemoteCore

/// Draw the snapshot locally. Demo mode keeps its bundled sample cards.
enum UsageCardFetch {
    static func you(_ design: YouCardDesign, summary: YouSummary, demo: Bool) async throws -> Data {
        if demo, design != .square, design != .replay { return try bundled(design) }
        return try await UsageCardRenderer.shared.draw(summary, design: design)
    }

    static func cost(_ design: CostCardDesign, summary: UsageSummary, demo: Bool) async throws -> Data {
        if demo { return try bundled(design) }
        return try await UsageCardRenderer.shared.draw(summary, design: design)
    }

    private static func bundled(_ design: some ShareCardDesign) throws -> Data {
        guard let url = Bundle.main.url(forResource: design.demoResource, withExtension: "png") else {
            throw CocoaError(.fileNoSuchFile)
        }
        return try Data(contentsOf: url)
    }
}
