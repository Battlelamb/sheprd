import Foundation
import Testing
@testable import SheprdGitHub
import SheprdRemoteCore

struct ReviewArchiveTests {
    private let target = PullRequestTarget(host: GitHubFixtures.host, owner: "lumen", repo: "hourglass", number: 84)

    private func archive(in directory: URL) -> ReviewArchive {
        #if os(macOS)
        // macOS can reject iOS file protection on temporary files with EPERM.
        // Keep atomic writes for these synthetic drafts and snapshots.
        ReviewArchive(directory: directory, protection: [])
        #else
        ReviewArchive(directory: directory)
        #endif
    }

    private func sample(_ old: String = "", _ new: String = "") throws -> HostedReview {
        let json = try GitHubFixtures.data("hosted_review")
        let text = String(decoding: json, as: UTF8.self)
        return try HostedReview(data: old.isEmpty ? json : Data(text.replacingOccurrences(of: old, with: new).utf8), target: target)
    }

    @Test func receiptPinsBothSides() throws {
        let pr = try sample()
        func receipt(_ url: String) throws -> GitPullHandoff {
            let fields: [String: Any] = [
                "provider": "github", "server": "github.com", "baseRepository": "lumen/hourglass",
                "headRepository": "sol/hourglass", "number": 84, "url": url, "baseRef": "main", "headRef": "fix/timer",
                "baseOid": pr.baseOid, "headOid": pr.head, "workingBranch": "local-timer", "account": "nia",
            ]
            return try JSONDecoder().decode(GitPullHandoff.self, from: JSONSerialization.data(withJSONObject: fields))
        }
        let published = try receipt("https://github.com/lumen/hourglass/pull/84")
        #expect(published.matches(pr))
        #expect(try !receipt("https://github.com/lumen/hourglass/pull/85").matches(pr))
        #expect(try !receipt("https://github.com@elsewhere.org/lumen/hourglass/pull/84").matches(pr))
        for (before, after) in [("sol/hourglass", "bob/hourglass"), ("01234567", "fedcba98"),
                                ("fix/timer", "Fix/timer"), ("nia", "other"), ("b713e8a", "0000000")] {
            let moved = try sample(before, after)
            #expect(!published.matches(moved))
            #expect(!moved.permits(.review(.approve, "", []), confirmed: pr))
        }
    }

    @Test func unreadableDraftIsNotAnEmptyReview() async throws {
        let dir = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: dir) }
        let disk = archive(in: dir)
        let pr = try sample()
        var draft = ReviewDraft()
        draft.summary = "Local only"
        try await disk.save(draft, for: pr, epoch: 0)
        let entries = try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)
        let file = try #require(entries.first { $0.pathExtension == "draft" })
        let unreadable = Data("truncated".utf8)
        try unreadable.write(to: file)
        await #expect(throws: DecodingError.self) { try await disk.load(pr, epoch: 0) }
        #expect(try Data(contentsOf: file) == unreadable)
    }

    @Test func firstPhoneReadRestoresAfterLeaseWithoutPatch() async throws {
        let dir = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: dir) }
        let disk = archive(in: dir)
        let pr = try sample()
        var saved = ReviewDraft()
        saved.revision = pr.revision
        saved.notes = [.init(path: "clock.ts", line: 42, side: "RIGHT", body: "Original")]
        saved.summary = "Phone"
        saved.uncertain = true
        try await disk.save(saved, for: pr, epoch: 0)
        #expect(try await disk.snapshot(target, login: "nia", epoch: 0) == nil)

        var session = ReviewDraftSession()
        var live = session.bind(pr, current: ReviewDraft(), persistent: false, restored: nil)
        #expect(session.belongs(to: pr))
        #expect(session.needsRestore(for: pr))
        let restored = try await disk.load(pr, epoch: 0)
        var empty = session
        #expect(empty.bind(pr, current: live, persistent: true, restored: restored) == saved)

        live.notes = [.init(path: "clock.ts", line: 42, side: "RIGHT", body: "Different")]
        live.summary = "Session"
        let combined = session.bind(pr, current: live, persistent: true, restored: restored)
        #expect(combined.summary == "Phone\n\nSession")
        #expect(combined.uncertain)
        #expect(combined.notes == live.notes)
        #expect(combined.stale.map(\.note) == saved.notes)
        #expect(!session.needsRestore(for: pr))
        try await disk.save(combined, for: pr, epoch: 0)
        #expect(try await disk.load(pr, epoch: 0) == combined)

        // Later refreshes must not resurrect removed comments or repeat the summary.
        let cleared = session.bind(pr, current: ReviewDraft(), persistent: false, restored: nil)
        #expect(!session.needsRestore(for: pr))
        #expect(!session.bind(pr, current: cleared, persistent: true, restored: combined).hasFeedback)
        let other = try sample("U1", "U2")
        #expect(session.needsRestore(for: other))
        #expect(!session.bind(other, current: combined, persistent: true, restored: nil).hasFeedback)
    }

    @Test func changedComparisonReconcilesBothDraftsBeforeCombining() throws {
        let pr = try sample()
        var session = ReviewDraftSession()
        var live = session.bind(pr, current: ReviewDraft(), persistent: false, restored: nil)
        live.summary = "Same"
        live.notes = [.init(path: "clock.ts", line: 3, side: "LEFT", body: "One")]
        var saved = live
        saved.notes.append(.init(path: "clock.ts", line: 5, side: "RIGHT", body: "Two"))
        let moved = try sample("01234567", "fedcba98")
        let next = session.bind(moved, current: live, persistent: true, restored: saved)
        #expect(next.summary == "Same")
        #expect(next.notes.isEmpty)
        #expect(next.stale.map(\.note) == saved.notes)
        #expect(next.revision == moved.revision)
    }

    @Test func patchEvictionKeepsDrafts() async throws {
        let dir = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: dir) }
        let disk = archive(in: dir)
        let original = try sample()
        var draft = ReviewDraft()
        draft.summary = "Unpublished"
        try await disk.save(draft, for: original, epoch: 0)
        let fixture = String(decoding: try GitHubFixtures.data("hosted_review"), as: UTF8.self)
        for number in 84...93 {
            let text = fixture.replacingOccurrences(of: "\"number\": 84", with: "\"number\": \(number)")
            var next = target
            next.number = UInt64(number)
            let review = try HostedReview(data: Data(text.utf8), target: next)
            try await disk.remember(ReviewSnapshot(review: review, files: nil), epoch: 0)
        }
        let paths = try FileManager.default.contentsOfDirectory(atPath: dir.path)
        #expect(paths.filter { $0.hasSuffix(".patch") }.count == 8)
        #expect(try await disk.load(original, epoch: 0) == draft)
    }

    @Test func archiveSurvivesReopenAndFencesSignOut() async throws {
        let dir = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: dir) }
        let disk = archive(in: dir)
        let pr = try sample()
        let patch = PullRequestFiles.Entry(filename: "clock.ts", patch: "@@ -1 +1 @@\n-old\n+new")
        var budget = 4096
        let files = PullRequestFiles(files: [try #require(patch.file(budget: &budget))], truncated: false)
        let item = ReviewSnapshot(review: pr, files: files)
        try await disk.remember(item, epoch: 0)
        var draft = ReviewDraft()
        draft.notes = [.init(path: "clock.ts", line: 1, side: "LEFT", body: "Keep this text")]
        draft.summary = "Summary"
        draft.revision = pr.revision
        draft.uncertain = true
        try await disk.save(draft, for: pr, epoch: 0)
        let reopened = archive(in: dir)
        let cached = try await reopened.snapshot(target, login: "nia", epoch: 0)
        #expect(cached?.files == files)
        #expect(try await reopened.snapshot(target, login: "other", epoch: 0) == nil)
        #expect(try await reopened.load(sample("U1", "U2"), epoch: 0) == nil)
        var saved = try #require(try await reopened.load(pr, epoch: 0))
        #expect(saved == draft)
        let next = try sample("01234567", "99999999")
        saved.reconcile(with: next)
        #expect(saved.notes.isEmpty)
        let old = try #require(saved.stale.first)
        let line = HostedReview.Inline(path: "clock.ts", line: 48, side: "RIGHT", body: "")
        let wrongRevision = saved.attach(old, to: line, revision: pr.revision)
        #expect(!wrongRevision)
        let attached = saved.attach(old, to: line, revision: next.revision)
        #expect(attached)
        #expect(saved.notes.first?.body == "Keep this text")
        #expect(saved.stale.isEmpty)
        let repeated = saved.attach(old, to: line, revision: next.revision)
        #expect(!repeated)
        try await reopened.clear(epoch: 1)
        try await reopened.save(saved, for: next, epoch: 0)
        #expect(try await reopened.load(next, epoch: 1) == nil)
        #expect(try await reopened.snapshot(target, login: "nia", epoch: 1) == nil)
    }
}
