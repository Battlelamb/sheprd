import SheprdRemoteCore
import XCTest
@testable import SheprdRemote

@MainActor
final class VaultDeliveryBatchTests: XCTestCase {
    func testConcurrentWriteIsReportedAsSupersededWithoutSaving() async throws {
        let previous = VaultDelivery(entryID: "id", computer: "vm", generation: 7, name: "K", fingerprint: "pin")
        let job = VaultDeliveryJob(id: "id", device: "vm", pin: "pin", previous: previous)
        let result = try await job.write(name: "K", dest: "env", value: VaultSecret("example"), save: { _ in
            XCTFail("Refusal saved")
        }) { request in
            XCTAssertEqual(request.items.count, 1)
            XCTAssertEqual(request.items.first?.expectedGeneration, previous.generation)
            return [VaultDeliverReceipt(name: "K", status: .refused, reason: .superseded)]
        }
        XCTAssertEqual(result, .superseded)
    }

    func testFirstDeliveryHasNoPreconditionAndSavesTheReceipt() async throws {
        let job = VaultDeliveryJob(id: "id", device: "vm", pin: "pin")
        var saved: [VaultDelivery] = []
        let result = try await job.write(
            name: "K", dest: "env", value: VaultSecret("example"), save: { saved.append($0) }
        ) { request in
            XCTAssertEqual(request.items.count, 1)
            XCTAssertNil(request.items.first?.expectedGeneration)
            return [VaultDeliverReceipt(name: "K", status: .written, generation: 7)]
        }
        XCTAssertEqual(result, .written)
        XCTAssertEqual(saved.map(\.generation), [7])
    }
}
