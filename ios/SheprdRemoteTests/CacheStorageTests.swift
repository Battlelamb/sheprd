import Foundation
import XCTest
@testable import SheprdRemote

final class CacheStorageTests: XCTestCase {
    private let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: root)
    }

    private func put(_ path: String, bytes: Int, at time: TimeInterval = 1) throws {
        let url = root.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 0, count: bytes).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: time)], ofItemAtPath: url.path)
    }

    private func kept(_ path: String) -> Bool {
        FileManager.default.fileExists(atPath: root.appendingPathComponent(path).path)
    }

    func testOneBudgetAcrossComputersAndSeparatePreviewAllowance() throws {
        let cache = CacheStorage(folder: root, chatBytes: 10, previewBytes: 4)
        try put("a/chats/p.json", bytes: 7)
        try put("b/chats/q.json", bytes: 6, at: 2)
        try put("b/library/previews/old.jpg", bytes: 3)
        try put("a/library/previews/new.jpg", bytes: 4, at: 2)
        try put("a/drafts/p.json", bytes: 100)
        try put("a/home.json", bytes: 5)
        XCTAssertEqual(cache.size().total, 125)
        cache.trim()
        XCTAssertFalse(kept("a/chats/p.json"))
        XCTAssertTrue(kept("b/chats/q.json"))
        XCTAssertFalse(kept("b/library/previews/old.jpg"))
        XCTAssertTrue(kept("a/library/previews/new.jpg"))
        XCTAssertEqual(cache.size(), CacheStorage.Size(chats: 6, previews: 4, other: 105))
    }

    func testOversizedSnapshotDoesNotDisplaceSmallerOnesOrADraft() throws {
        let cache = CacheStorage(folder: root, chatBytes: 5)
        try put("a/chats/small.json", bytes: 5)
        try put("a/chats/large.json", bytes: 20, at: 2)
        try put("a/drafts/large.json", bytes: 30)
        cache.trim()
        XCTAssertTrue(kept("a/chats/small.json"))
        XCTAssertFalse(kept("a/chats/large.json"))
        XCTAssertTrue(kept("a/drafts/large.json"))
    }

    func testPerComputerCountStillAppliesForTinyChats() throws {
        let cache = CacheStorage(folder: root)
        for i in 1...25 { try put("a/chats/\(i).json", bytes: 1, at: Double(i)) }
        try put("b/chats/1.json", bytes: 1)
        cache.trim()
        XCTAssertFalse(kept("a/chats/1.json"))
        XCTAssertTrue(kept("b/chats/1.json"))
        XCTAssertEqual(cache.size().chats, 25)
    }
}
