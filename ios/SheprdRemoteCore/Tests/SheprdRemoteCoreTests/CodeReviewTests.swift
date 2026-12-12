import Foundation
import Testing
@testable import SheprdRemoteCore

struct CodeReviewTests {
    @Test func filterAndQuoteWithOrderedImages() throws {
        for path in ["__tests__/a.js", "src/androidTest/X.kt", "UI/FlowTests.swift", "a.test.ts", "b.spec.ts", "a_test.go", "test_a.py"] {
            #expect(ChangedFile(path: path, status: .added, shown: .text).isTestFile)
        }
        for path in ["contest.rs", "latest/view.ts", "src/testing.ts"] {
            #expect(!ChangedFile(path: path, status: .added, shown: .text).isTestFile)
        }
        let file = FileDiff(path: "a", shown: .text, lines: [DiffLine(kind: .removed, old: 7, text: "gone")], truncated: false)
        var a = try #require(ReviewComment(file: file, source: "Turn 2", start: 0, end: 0))
        #expect(a.appendingQuote(to: "Keep  ") == "Keep  \n\na · Turn 2 · Line old 7\n    old 7 - gone")
        #expect(a.appendingQuote(to: String(repeating: "🧪", count: 65536)) == nil)
        a.text = "First"
        a.images = [Data([1]), Data([2])]
        var b = a
        b.text = "Second"
        let prompt = try #require(ReviewComment.prompt([a, b]))
        #expect(prompt.contains("Second\nSee attached image 3.\nSee attached image 4."))
        #expect(ReviewComment.prompt([a, b, a]) == nil)
        #expect(!a.quote.contains("First"))
    }

    @Test func snapshotsAndRanges() throws {
        let patch = """
        diff --git a/a file b/a file
        --- a/a file
        +++ b/a file
        @@ -41,2 +41,3 @@
         before
        -old
        +one
        +two
        @@ -60 +61 @@
        -later
        +last
        diff --git a/b b/b
        --- a/b
        +++ /dev/null
        @@ -1 +0,0 @@
        -gone
        """
        let turn = TurnSummary(durationMs: 1, end: .done, patch: patch)
        let entries = [Entry(id: 1, kind: .user(text: "Do it", files: 0)), Entry(id: 2, kind: .turn(turn)),
                       Entry(id: 3, kind: .turn(TurnSummary(durationMs: 0, end: .done)))]
        let turns = ReviewTurn.history(entries)
        #expect(turns.map(\.id) == [3, 2])
        #expect(turns[0].files.isEmpty)
        #expect(turns[1].changes.files.last?.status == .deleted)
        let files = turns[1].files
        #expect(files.map(\.path) == ["a file", "b"])
        let a = try #require(ReviewComment(file: files[0], source: "Turn 1", start: 4, end: 3, text: "fix"))
        #expect(a.range == "Lines 42–43")
        #expect(ReviewComment(file: files[0], source: "Turn 1", start: 3, end: 6) == nil)
        let b = try #require(ReviewComment(file: files[1], source: "Turn 1", start: 1, end: 1, text: "restore"))
        let prompt = try #require(ReviewComment.prompt([a, b]))
        #expect(prompt.contains("42 + one") && prompt.contains("old 1 - gone"))
        #expect(!prompt.contains("later"))
        #expect(ReviewComment.prompt(Array(repeating: a, count: 33)) == nil)
        #expect(ReviewComment.prompt([]) == nil)
    }

    @Test func reportedEditsAreScopedAndFailuresExcluded() throws {
        let entries = try JSONDecoder().decode([Entry].self, from: Data("""
        [{"id":1,"kind":{"type":"tool","call_id":"a","title":"edit","status":"completed","content":[
          {"type":"diff","path":"a","old":"x","new":"y"},{"type":"diff","path":"a","old":"y","new":"z"}]}},
         {"id":2,"kind":{"type":"tool","call_id":"b","title":"edit","status":"failed","content":[
          {"type":"diff","path":"b","new":"z"}]}},
         {"id":3,"kind":{"type":"turn","duration_ms":1,"end":"done"}}]
        """.utf8))
        let turn = try #require(ReviewTurn.history(entries).first)
        #expect(turn.reportedEdits)
        #expect(turn.files.map(\.path) == ["a"])
        #expect(turn.changes.files.first?.added == 2)
    }

    @Test func latestPromptLabelsTheTurnAndEmptyPatchOverridesToolEdits() throws {
        let entries = try JSONDecoder().decode([Entry].self, from: Data("""
        [{"id":1,"kind":{"type":"user","text":"First request","files":0}},
         {"id":2,"kind":{"type":"tool","call_id":"a","title":"edit","status":"completed","content":[
          {"type":"diff","path":"a","old":"x","new":"y"}]}},
         {"id":3,"kind":{"type":"user","text":"Undo that","files":0}},
         {"id":4,"kind":{"type":"turn","duration_ms":1,"end":"done","patch":""}}]
        """.utf8))
        let turn = try #require(ReviewTurn.history(entries, only: 4).first)
        #expect(turn.title == "Undo that")
        #expect(!turn.reportedEdits && turn.files.isEmpty)
        #expect(turn.attribution == "No changes in this turn")
        #expect(ReviewTurn.history([Entry(id: 5, kind: .turn(TurnSummary(durationMs: 1, end: .done)))])
            .first?.attribution == "Turn diff unavailable")
        var fallback = entries
        fallback[3].kind = .turn(TurnSummary(durationMs: 1, end: .done))
        #expect(ReviewTurn.history(fallback).first?.files.first?.path == "a")
    }

    @Test func metadataOnlyFilesAndQuotedPaths() throws {
        let patch = #"""
        diff --git a/a file b/a file
        old mode 100644
        new mode 100755
        diff --git a/before "b/after\tname"
        similarity index 100%
        rename from before
        rename to "after\tname"
        diff --git "a/tab\t\303\251\"\\.rs" "b/tab\t\303\251\"\\.rs"
        --- "a/tab\t\303\251\"\\.rs"
        +++ "b/tab\t\303\251\"\\.rs"
        @@ -1 +1 @@
        -before
        +after
        diff --git "a/img\303\251.png" "b/img\303\251.png"
        Binary files "a/img\303\251.png" and "b/img\303\251.png" differ
        diff --git a/old b/old
        deleted file mode 100644
        diff --git a/empty b/empty
        new file mode 100644
        """#
        let summary = TurnSummary(durationMs: 1, end: .done, patch: patch)
        let turn = try #require(ReviewTurn.history([Entry(id: 1, kind: .turn(summary))]).first)
        let name = "tab\té\"\\.rs"
        #expect(turn.files.map(\.path) == ["a file", "after\tname", name, "imgé.png", "old", "empty"])
        #expect(turn.changes.files.map(\.status) == [.modified, .renamed, .modified, .modified, .deleted, .added])
        #expect(turn.changes.files[1].oldPath == "before")
        #expect(turn.files[3].shown == .binary && turn.changes.files[3].added == nil)
        #expect(turn.files.filter { $0.lines.isEmpty }.compactMap(\.note).count == 5)
        #expect(turn.files[5].note?.contains("empty") == true)
        let comment = try #require(ReviewComment(file: turn.files[2], source: "Turn 1", start: 2, end: 2, text: "Fix"))
        #expect(ReviewComment.prompt([comment])?.contains("\n\(name) · Turn 1 · Line 1") == true)
    }

    @Test func malformedQuotedPathDoesNotMisattributeCode() throws {
        let patch = #"""
        diff --git a/valid b/valid
        old mode 100644
        new mode 100755
        diff --git a/bad b/bad
        --- a/bad
        +++ "b/\777"
        @@ -1 +1 @@
        -before
        +after
        """#
        let summary = TurnSummary(durationMs: 1, end: .done, patch: patch)
        let turn = try #require(ReviewTurn.history([Entry(id: 1, kind: .turn(summary))]).first)
        #expect(turn.files.map(\.path) == ["valid"])
        #expect(turn.incomplete && turn.files[0].lines.isEmpty)
    }

    @Test func unifiedPatchCountsLinesBeforeStartingTheNextFile() throws {
        let patch = #"""
        --- a/first
        +++ b/first
        @@ -1,2 +1,2 @@
         context
        --- old heading
        \ No newline at end of file
        +++ new heading
        \ No newline at end of file
        --- /dev/null
        +++ "b/next\tfile"
        @@ -0,0 +1 @@
        +second
        --- a/last
        +++ /dev/null
        @@ -9 +0,0 @@
        -removed
        """#
        let summary = TurnSummary(durationMs: 1, end: .done, patch: patch)
        let turn = try #require(ReviewTurn.history([Entry(id: 1, kind: .turn(summary))]).first)
        #expect(!turn.incomplete)
        #expect(turn.files.map(\.path) == ["first", "next\tfile", "last"])
        #expect(turn.changes.files.map(\.status) == [.modified, .added, .deleted])
        #expect(turn.files[0].lines.map(\.kind) == [.hunk, .context, .removed, .meta, .added, .meta])
        #expect(turn.files[0].lines[4].text == "++ new heading")
        let note = try #require(ReviewComment(file: turn.files[1], source: "Turn 1", start: 1, end: 1, text: "Fix"))
        #expect(note.quote == "next\tfile · Turn 1 · Line 1\n    1 + second")
        #expect(turn.files[2].lines.last?.old == 9)
    }
}
