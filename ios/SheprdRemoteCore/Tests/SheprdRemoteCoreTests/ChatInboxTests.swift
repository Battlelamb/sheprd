import Foundation
import Testing
@testable import SheprdRemoteCore

struct ChatInboxTests {
    @Test func conditionalActionsKeepIdentityAndDeadline() throws {
        let wire = #"{"session":"AE4B395B-998D-4207-9210-AEB124EA049B","revision":9,"settled":false,"limited":true,"scheduled":false,"changed":false,"attempted":false,"expired":false,"reset_ms":1234567890000}"#
        let state = try JSONDecoder().decode(ChatInbox.self, from: Data(wire.utf8))
        #expect(state.folder == .active)
        #expect(state.pushEnabled == nil)
        let muted = wire.replacingOccurrences(of: "{", with: #"{"push_enabled":false,"#)
        let chat = try JSONDecoder().decode(ChatInbox.self, from: Data(muted.utf8))
        #expect(chat.pushEnabled == false)
        let unmute = try JSONEncoder().encode(chat.edit(.unmutePush))
        #expect(String(decoding: unmute, as: UTF8.self).contains("unmute_push"))
        let edit = state.edit(.untilReset)
        #expect(edit.session == state.session)
        #expect(edit.revision == 9)
        #expect(edit.until_ms == 1234567890000)
        let encoded = try JSONEncoder().encode(edit)
        #expect(String(decoding: encoded, as: UTF8.self).contains("until_reset"))
        let snoozed = wire.replacingOccurrences(of: "reset_ms", with: "until_ms")
        #expect(try JSONDecoder().decode(ChatInbox.self, from: Data(snoozed.utf8)).folder == .snoozed)
    }
}
