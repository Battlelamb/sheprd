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

    func testResumeWaitsForReadAndRetainsSavedRevisionUntilReapply() throws {
        let base = file("a.swift", "before")
        let current = file("a.swift", "after")
        let saved = WorktreeDraft(base: base, text: "local edits")
        var state = WorktreeRecovery()
        state.install(nil, saved: saved)
        state.beginRead(base.path)
        XCTAssertNil(state.resume(), "Retry must hide the previous offer while reading the host.")
        state.install(current, saved: saved)
        let resumed = try XCTUnwrap(state.resume())
        XCTAssertEqual(resumed.text, "local edits")
        XCTAssertEqual(state.document?.revision, "before")
        XCTAssertEqual(state.latest?.revision, "after")
        XCTAssertNil(state.resume())
        state.install(current)
        XCTAssertEqual(state.document?.revision, "after")
        XCTAssertNil(state.latest)
    }

    func testCopyKeepsItsOwnRecoveryPathOnDiscardAndRetry() throws {
        let original = file("original.txt", "one")
        let copy = file("copy.txt", "two")
        var state = WorktreeRecovery()
        state.install(original)
        state.install(copy)
        let active = try XCTUnwrap(state.path)
        XCTAssertEqual(active, copy.path)
        state.beginRead(active)
        state.install(nil)
        XCTAssertEqual(state.path, copy.path)
        XCTAssertNil(state.offered)
        state.install(nil, saved: WorktreeDraft(base: copy, text: "recover deleted copy"))
        XCTAssertEqual(state.resume()?.base.path, copy.path)
        XCTAssertNil(state.latest)
    }

    private func file(_ path: String, _ revision: String) -> WorktreeDocument {
        WorktreeDocument(path: path, text: revision, revision: revision, editable: true, crlf: false, bom: false)
    }
}
