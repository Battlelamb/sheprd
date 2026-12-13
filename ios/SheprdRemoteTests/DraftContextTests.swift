import XCTest
#if !CONTEXT_STANDALONE
@testable import SheprdRemote
#endif

final class DraftContextTests: XCTestCase {
    private let quote = DraftContext(device: "studio", workspace: "w", destinationEpoch: "session", kind: .file,
                                     label: "a.ts", origin: "Studio", branch: "fix", checkout: "opaque",
                                     path: "src/a.ts", revision: "private-id", first: 3, last: 4, text: "a\nb")

    func testTokenConsumesOnlyItsRange() throws {
        let text = "🪐 fix @foo then test"
        let match = try XCTUnwrap(ContextTrigger.detect(text, cursor: "🪐 fix @foo".utf16.count))
        XCTAssertEqual(match.removing(from: text), "🪐 fix  then test")
        XCTAssertNil(match.removing(from: "🪐 fix @bar then test"))
        XCTAssertTrue(try XCTUnwrap(ContextTrigger.detect("#18", cursor: 3)).pull)
        for text in ["name@host", "` @path", "```swift\n@no", "~~~\n#18", "x#1"] {
            XCTAssertNil(ContextTrigger.detect(text, cursor: text.utf16.count))
        }
    }

    func testExactPreviewAndRoundTrip() throws {
        let copy = try JSONDecoder().decode(DraftContext.self, from: JSONEncoder().encode(quote))
        XCTAssertEqual(copy, quote)
        XCTAssertEqual(DraftContext.message("why?", [quote]), "why?\n\nFile · Studio · fix · src/a.ts 3–4\n> a\n> b")
        XCTAssertEqual(DraftContext.message("unchanged", []), "unchanged")
    }

    func testDestinationAndBudgets() throws {
        XCTAssertThrowsError(try DraftContext.check([quote], device: "laptop", epoch: "session"))
        XCTAssertThrowsError(try DraftContext.check([quote], device: "studio", epoch: "reused"))
        XCTAssertThrowsError(try DraftContext.check(Array(repeating: quote, count: 9), device: "studio", epoch: "session"))
        var full = quote
        full.text = String(repeating: "β", count: 4096)
        try DraftContext.check(Array(repeating: full, count: 4), device: "studio", epoch: "session")
        XCTAssertThrowsError(try DraftContext.check(Array(repeating: full, count: 5), device: "studio", epoch: "session"))
        full.text?.append("x")
        XCTAssertThrowsError(try DraftContext.check([full], device: "studio", epoch: "session"))
    }
}
