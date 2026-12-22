import XCTest
@testable import SheprdRemote

final class SearchEchoesTests: XCTestCase {
    /// `texts` typed one after the other while Luau still shows `published`.
    private func typed(_ texts: [String], published: String = "") -> SearchEchoes {
        var echoes = SearchEchoes()
        for text in texts { XCTAssertTrue(echoes.edited(to: text, published: published), text) }
        return echoes
    }

    func testALateAnswerIsNotLuausOwnText() {
        var echoes = typed(["r", "re", "rel", "rela"])
        XCTAssertTrue(echoes.returned("rel"))
        XCTAssertTrue(echoes.returned("rela"))
        XCTAssertFalse(echoes.returned("rel"), "Answered already: Luau set it itself")
    }

    func testATextTypedTwiceIsAnsweredTwice() {
        var echoes = typed(["a", "", "a"])
        for text in ["a", "", "a"] { XCTAssertTrue(echoes.returned(text)) }
        XCTAssertFalse(echoes.returned("a"))
    }

    func testDeletingBackToWhatLuauShowsIsSentToo() {
        // "b" typed and deleted before Luau answered it.
        var echoes = typed(["ab", "a"], published: "a")
        XCTAssertTrue(echoes.returned("ab"))
        XCTAssertTrue(echoes.returned("a"))
    }

    func testTheTextLuauShowsIsNotSentBack() {
        var echoes = SearchEchoes()
        XCTAssertFalse(echoes.edited(to: "relay", published: "relay"))
        XCTAssertTrue(echoes.edited(to: "rela", published: "relay"))
        XCTAssertFalse(echoes.edited(to: "rela", published: "relay"), "On its way already")
    }

    func testLuausOwnTextIsTaken() {
        var echoes = typed(["relay"])
        XCTAssertFalse(echoes.returned("cleared"))
        XCTAssertFalse(echoes.edited(to: "cleared", published: "cleared"), "Set by Luau, not typed")
    }
}
