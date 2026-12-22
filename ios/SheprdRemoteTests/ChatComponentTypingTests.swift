import MoonKit
import MoonUI
import SwiftUI
import XCTest
@testable import SheprdRemote

/// A component's text field while its answers, from another thread, land
/// between one key and the next.
@MainActor
final class ChatComponentTypingTests: XCTestCase {
    func testKeysTypedWhileItAnswersAllStay() async throws {
        let components = ChatComponents()
        let component = components.component("typing", source: """
            local ui = require("@sheprd/ui")
            return sheprd.mod {
              init = function() return { note = "" } end,
              update = function(state, msg)
                state[msg.id] = msg.value
                return state
              end,
              view = function(state)
                return ui.input { id = "note", value = state.note, placeholder = "Add a note" }
              end,
            }
            """)
        guard case let .running(workspace) = component.state else { return XCTFail("It did not start") }
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UIHostingController(rootView: MoonInline().environment(workspace))
        window.makeKeyAndVisible()
        defer { window.isHidden = true }

        var found: UITextField?
        for _ in 0..<200 where found == nil {
            try await Task.sleep(for: .milliseconds(20))
            found = Self.field(in: window)
        }
        let field = try XCTUnwrap(found, component.problem ?? "No field")
        XCTAssertTrue(field.becomeFirstResponder())

        // Waits of many lengths, so that some answers land right after a key.
        for round in 0..<20 {
            field.selectAll(nil)
            field.deleteBackward()
            try await settle(workspace)
            var typed = ""
            for index in 0..<30 {
                let key = String(UnicodeScalar(UInt8(97 + index % 26)))
                field.insertText(key)
                typed += key
                try await Task.sleep(for: .microseconds((index * 7 + round * 13) % 40 * 100))
            }
            try await settle(workspace)
            XCTAssertEqual(field.text, typed, "Round \(round)")
        }
    }

    private func settle(_ workspace: Workspace) async throws {
        for _ in 0..<3 {
            try await Task.sleep(for: .milliseconds(20))
            while workspace.isAnswering { try await Task.sleep(for: .milliseconds(5)) }
        }
    }

    private static func field(in view: UIView) -> UITextField? {
        (view as? UITextField) ?? view.subviews.lazy.compactMap { field(in: $0) }.first
    }
}
