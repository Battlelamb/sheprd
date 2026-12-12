import XCTest
@testable import SheprdRemote

final class WorktreeFilesTests: XCTestCase {
    func testRangeIncludesBothEndsAndBoundsBytes() {
        let rows = ["alpha", "β", "", "last"]
        XCTAssertEqual(WorktreeDocument.excerpt(rows, 2...3), "β\n")
        XCTAssertNil(WorktreeDocument.excerpt(rows, 0...2))
        XCTAssertNil(WorktreeDocument.excerpt(rows, 1...5))
        XCTAssertNil(WorktreeDocument.excerpt(Array(repeating: "", count: 101), 1...101))
        XCTAssertNil(WorktreeDocument.excerpt([String(repeating: "β", count: 4097)], 1...1))
    }

    func testGuardedWriteAndConflictWire() throws {
        let save = FileQuery(action: .save, branch: "topic", checkout: "checkout", path: "file.txt",
                             revision: "before", text: "a\nb", crlf: true, bom: true)
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(save)) as? [String: Any]
        XCTAssertEqual(json?["revision"] as? String, "before")
        XCTAssertEqual(json?["text"] as? String, "a\nb")
        XCTAssertEqual(json?["crlf"] as? Bool, true)
        XCTAssertEqual(json?["bom"] as? Bool, true)
        let wire = #"{"checkout":"","entries":[],"more":false,"partial":false,"document":null,"error":"conflict"}"#
        XCTAssertEqual(try JSONDecoder().decode(FileAnswer.self, from: Data(wire.utf8)).error, "conflict")
    }
}
