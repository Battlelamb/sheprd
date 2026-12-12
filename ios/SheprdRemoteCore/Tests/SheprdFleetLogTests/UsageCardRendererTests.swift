import Foundation
import SheprdFleetLog
import SheprdRemoteCore
import Testing

@Suite struct UsageCardRendererTests {
    @Test func drawsBothSummariesWithoutAComputer() async throws {
        let usage = UsageSummary(range: .month, since: 0, until: 1, bucket: .day, totals: UsageTotals())
        let you = YouSummary(range: .week, since: 0, until: 1)
        let receipt = try await UsageCardRenderer.shared.draw(usage, design: .receipt)
        let grid = try await UsageCardRenderer.shared.draw(you, design: .grid)
        let signature = Data([137, 80, 78, 71, 13, 10, 26, 10])
        #expect(receipt.starts(with: signature))
        #expect(grid.starts(with: signature))
        #expect(receipt != grid)
    }
}
