import XCTest
@testable import SheprdRemote

final class MCPTests: XCTestCase {
    func testPasteDropsHeadersAndEnvironmentBeforeEncoding() throws {
        let form = try MCPForm.parse(#"{"mcpServers":{"demo":{"url":"https://example.org/mcp","headers":{"X-Key":"discard"},"env":{"A":"discard"}}}}"#)
        XCTAssertTrue(form.redacted)
        let body = try JSONEncoder().encode(MCPRequest(op: "add", policy: MCPPolicy(), server: form.server()))
        let text = String(decoding: body, as: UTF8.self)
        XCTAssertFalse(text.contains("discard"))
        XCTAssertFalse(text.contains("revision"))
        XCTAssertThrowsError(try MCPForm(name: "demo", target: "/bin/stub", command: true, secretNames: "KEY=value").server())
        XCTAssertThrowsError(try MCPForm(name: "demo", target: "https://example.org", auth: "header", header: "X-Key: value").server())
        XCTAssertThrowsError(try MCPForm.parse(#"{"mcp_servers":{"demo":{"url":"https://example.org/?key=value"}}}"#))
        XCTAssertThrowsError(try MCPForm.parse(#"{"mcpServers":{"demo":{"command":"test","args":["--token","value"]}}}"#))
    }

    func testInventoryIsBoundToRevisionAgentAndFolder() throws {
        let text = """
        {"schema":1,"online":true,"sync":false,"sync_revision":"sync","folders":{"one":"Project"},
         "agents":{"codex":"Codex"},"unsupported":["pi"],"features":[],"catalogue":[],
         "servers":[{"id":"a","name":"s","approved":true,"shared":false,"enabled":true,"revision":"now",
         "auth":"none","agents":["codex"],"policy":{"folders":{"one":true},"future":false,"separate":true}}],
         "inventory":[{"revision":"old","agent":"","tools":["old"],"partial":false},
         {"revision":"now","agent":"codex","folder":"one","tools":["s__list"],"partial":false}]}
        """
        let data = try JSONDecoder().decode(MCPOverview.self, from: Data(text.utf8))
        let row = try XCTUnwrap(data.servers.first)
        XCTAssertEqual(data.tools(row, agent: "codex", folder: "one"), ["s__list"])
        XCTAssertTrue(data.tools(row, agent: "codex", folder: "two").isEmpty)
        XCTAssertTrue(data.tools(row, agent: "claude", folder: "one").isEmpty)
    }

    func testLegacyVersionRemainsOpaque() throws {
        let text = #"{"id":"a","name":"s","approved":true,"enabled":true,"shared":false,"authentication":false,"signed":false,"version":"18446744073709551615"}"#
        let row = try JSONDecoder().decode(MCPServer.self, from: Data(text.utf8))
        XCTAssertFalse(row.attention)
        XCTAssertEqual(row.version, "18446744073709551615")
    }
}
