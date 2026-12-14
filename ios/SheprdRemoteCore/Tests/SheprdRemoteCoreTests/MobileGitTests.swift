import Foundation
import Testing
@testable import SheprdRemoteCore

struct MobileGitTests {
    @Test func reviewIsBoundToTheSideAndSnapshot() throws {
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("Fixtures/v2/mobile_git.json")
        let answer = try JSONDecoder().decode(GitReply.self, from: Data(contentsOf: fixture))
        let s = try #require(answer.status)
        #expect(s.staged.count == 1 && s.unstaged.count == 1)
        #expect(s.reviewAction(path: "clock", staged: true, snapshot: "first")?.action == .unstage)
        #expect(s.reviewAction(path: "clock", staged: false, snapshot: "first")?.action == .stage)
        #expect(s.reviewAction(path: "clock", staged: false, snapshot: "old") == nil)
        #expect(s.canPush && !s.canAdvance)
        let pull = try #require(answer.pull)
        #expect(pull.valid && pull.baseRepository != pull.headRepository)
        #expect(pull.headOid == s.tip && pull.workingBranch == "day")
        #expect(GitRequest(.commit).id != GitRequest(.commit).id)
        #expect(!GitAction.receipt.writes && !GitAction.preview.writes)
    }
}
