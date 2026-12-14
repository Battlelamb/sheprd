import Foundation
import Testing
@testable import SheprdRemoteCore

struct QueueEditTests {
    @Test func commandsUseLiveTokensAndOpaqueUploads() throws {
        let token = UUID()
        let id = UUID()
        let encoder = JSONEncoder()
        let edit = ChatCommand.editQueued(id: id, token: token, text: "new", keep: [1], uploads: ["picture"])
        let body = try JSONSerialization.jsonObject(with: encoder.encode(edit)) as? [String: Any]
        #expect(body?["command"] as? String == "edit_queued")
        #expect(body?["keep"] as? [Int] == [1])
        #expect(body?["edit_token"] as? String == token.uuidString)
        #expect(body?["attachments"] as? [[String: String]] == [["path": "picture"]])
        #expect(Expected(edit) == nil)
        let answer = ChatCommand.answerWithFile(permission: 7, token: token, text: "", upload: "doc")
        let sent = try JSONSerialization.jsonObject(with: encoder.encode(answer)) as? [String: Any]
        #expect(sent?["command"] as? String == "answer_with_file")
        #expect(sent?["file_token"] as? String == token.uuidString)
        #expect(sent?["attachment"] as? [String: String] == ["path": "doc"])
        #expect(Expected(answer) == .answer(7))
    }

    @Test func olderRowsAndQuestionsHaveNoActions() throws {
        let decoder = JSONDecoder()
        let id = UUID()
        let row = Data(#"{"text":"old","id":"\#(id)"}"#.utf8)
        #expect(try decoder.decode(Queued.self, from: row).editToken == nil)
        let question = Data(#"{"text":"which?"}"#.utf8)
        #expect(try decoder.decode(AskedQuestion.self, from: question).fileToken == nil)
        var capable = try decoder.decode(AskedQuestion.self, from: question)
        capable.fileToken = id
        #expect(try decoder.decode(AskedQuestion.self, from: JSONEncoder().encode(capable)).fileToken == id)
        let waiting = Queued(text: "held", held: true, editToken: id)
        #expect(try decoder.decode(Queued.self, from: JSONEncoder().encode(waiting)) == waiting)
    }
}
