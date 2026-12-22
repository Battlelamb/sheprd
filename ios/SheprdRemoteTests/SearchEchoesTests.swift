import XCTest
@testable import SheprdRemote

final class SearchEchoesTests: XCTestCase {
    func testALateAnswerIsNotLuausOwnText() {
        var echoes = SearchEchoes()
        for text in ["r", "re", "rel", "rela"] { echoes.sent(text) }
        XCTAssertTrue(echoes.returned("rel"))
        XCTAssertTrue(echoes.returned("rela"))
        XCTAssertFalse(echoes.returned("rel"), "Answered already: Luau set it itself")
    }

    func testATextTypedTwiceIsAnsweredTwice() {
        var echoes = SearchEchoes()
        for text in ["a", "", "a"] { echoes.sent(text) }
        for text in ["a", "", "a"] { XCTAssertTrue(echoes.returned(text)) }
        XCTAssertFalse(echoes.returned("a"))
    }

    func testLuausOwnTextIsTaken() {
        var echoes = SearchEchoes()
        XCTAssertFalse(echoes.returned(""))
        echoes.sent("relay")
        XCTAssertFalse(echoes.returned("cleared"))
    }
}
