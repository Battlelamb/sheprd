import Foundation
import Testing
@testable import SheprdGitHub
@testable import SheprdRemoteCore

struct HostedReviewTests {
    private let target = PullRequestTarget(host: GitHubFixtures.host, owner: "lumen", repo: "hourglass", number: 84)

    private func fixture(_ from: String = "", _ to: String = "") throws -> Data {
        let data = try GitHubFixtures.data("hosted_review")
        guard !from.isEmpty else { return data }
        return Data(String(decoding: data, as: UTF8.self).replacingOccurrences(of: from, with: to).utf8)
    }

    @Test func confirmedRevisionOnly() throws {
        let original = try HostedReview(data: fixture(), target: target)
        #expect(original.fork && original.writer)
        #expect(original.checks.first?.job == 12345678901)
        #expect(original.threads.first?.comments.count == 2)
        for action: HostedReview.Action in [
            .reply("TH1", "Thanks"), .resolve("TH1", true), .viewed("clock.ts", true), .review(.approve, "", []),
            .reviewer("kim", remove: true), .setDraft(true), .edit("New title", "Text"), .close(true), .rerun(512),
        ] {
            #expect(original.permits(action, confirmed: original))
            for (key, value) in [("U1", "U2"), ("b713e8a", "abcdef0"), ("main", "release"), ("P1", "P2")] {
                let fresh = try HostedReview(data: fixture(key, value), target: target)
                #expect(!fresh.permits(action, confirmed: original))
            }
        }
        let fork = try HostedReview(data: fixture("WRITE", "READ"), target: target)
        #expect(!fork.permits(.rerun(512), confirmed: fork))
        let own = try HostedReview(data: fixture("\"viewerDidAuthor\": false", "\"viewerDidAuthor\": true"), target: target)
        #expect(!own.permits(.review(.approve, "", []), confirmed: own))
        #expect(!original.permits(.review(.changes, " ", []), confirmed: original))
        let edited = try HostedReview(data: fixture("Clamp timer values", "Edited elsewhere"), target: target)
        #expect(!edited.permits(.edit("New", "Body"), confirmed: original))
    }

    @Test func pendingServerReviewStaysSeparate() throws {
        let data = try fixture("\"totalCount\": 0", "\"totalCount\": 1")
        let raw = String(decoding: data, as: UTF8.self).replacingOccurrences(of: "SUBMITTED", with: "PENDING")
        let pending = try HostedReview(data: Data(raw.utf8), target: target)
        #expect(pending.threads.first?.comments.first?.pending == true)
        #expect(!pending.permits(.reply("TH1", "Thanks"), confirmed: pending))
        #expect(!pending.permits(.review(.approve, "", []), confirmed: pending))
    }

    @Test func publishesInlineOnConfirmedCommit() async throws {
        let original = try HostedReview(data: fixture(), target: target)
        let fake = FakeTransport([try GitHubFixtures.response("hosted_review"), GitHubResponse(status: 201)])
        let api = GitHubAPI(transport: fake.transport)
        let action = HostedReview.Action.review(.changes, "Clamp", [.init(path: "clock.ts", line: 42, side: "RIGHT", body: "Test")])
        let result = try await api.perform(action, confirmed: original, token: GitHubToken("fixture"))
        #expect(result == .accepted)
        let request = try #require(fake.requests.last)
        #expect(request.url?.path == "/repos/lumen/hourglass/pulls/84/reviews")
        let data = try #require(request.httpBody)
        let input = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(input["commit_id"] as? String == original.head)
        #expect(input["event"] as? String == "REQUEST_CHANGES")
        #expect((input["comments"] as? [[String: Any]])?.first?["line"] as? Int == 42)
    }

    @Test func noWriteOnStaleHeadAndNoReplayAfterLostResponse() async throws {
        let snapshot = try HostedReview(data: fixture(), target: target)
        let fake = FakeTransport([GitHubResponse(status: 200, body: try fixture("b713e8a", "abcdef0"))])
        let api = GitHubAPI(transport: fake.transport)
        let token = GitHubToken("fixture")
        let stale = try await api.perform(.rerun(512), confirmed: snapshot, token: token)
        #expect(stale == .changed)
        #expect(fake.requests.count == 1)
        fake.enqueue(try GitHubFixtures.response("hosted_review"))
        let lost = try await api.perform(.reply("TH1", "hello"), confirmed: snapshot, token: token)
        #expect(lost == .uncertain)
        #expect(fake.requests.count == 3)
    }

    @Test func workspaceBadgeMustAgree() {
        var workspace = GitHubFixtures.workspace()
        workspace.pullRequest = .init(number: 84, url: "https://github.com/lumen/hourglass/pull/84", tone: .attention)
        #expect(PullRequestTarget.badge(workspace) == nil)
        workspace.github = nil
        #expect(PullRequestTarget.badge(workspace) == target)
        workspace.pullRequest?.url = "https://github.com/lumen/hourglass/pull/85"
        #expect(PullRequestTarget.badge(workspace) == nil)
    }
}
