package org.sheprd.model

import org.junit.Assert.*
import org.junit.Test

class CodeReviewTests {
    @Test fun filterAndQuoteWithOrderedImages() {
        for (path in listOf("__tests__/a.js", "src/androidTest/X.kt", "UI/FlowTests.swift", "a.test.ts", "b.spec.ts", "a_test.go", "test_a.py")) {
            assertTrue(ChangedFile(path).isTestFile)
        }
        for (path in listOf("contest.rs", "latest/view.ts", "src/testing.ts")) assertFalse(ChangedFile(path).isTestFile)
        val file = FileDiff("a", lines = listOf(DiffLine(DiffLine.Kind.REMOVED, old = 7, text = "gone")))
        val selection = requireNotNull(ReviewComment.select(file, "Turn 2", 0, 0))
        assertEquals("Keep  \n\na · Turn 2 · Line old 7\n    old 7 - gone", selection.appendingQuote("Keep  "))
        assertNull(selection.appendingQuote("🧪".repeat(65536)))
        val a = selection.copy(text = "First", images = listOf(byteArrayOf(1), byteArrayOf(2)))
        val b = a.copy(text = "Second")
        assertTrue(requireNotNull(ReviewComment.prompt(listOf(a, b))).contains("Second\nSee attached image 3.\nSee attached image 4."))
        assertNull(ReviewComment.prompt(listOf(a, b, a)))
        assertFalse(a.quote.contains("First"))
    }

    @Test fun snapshotsAndRanges() {
        val patch = """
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
        """.trimIndent()
        val entries = listOf(Entry(1, EntryKind.User("Do it")), Entry(2, EntryKind.TurnEntry(1, TurnEnd.DONE, patch = patch)),
            Entry(3, EntryKind.TurnEntry(1, TurnEnd.DONE)))
        val turns = ReviewTurn.history(entries)
        assertEquals(listOf(3L, 2L), turns.map { it.id })
        assertTrue(turns.first().files.isEmpty())
        assertEquals("deleted", turns.last().changes.files.last().status)
        val files = turns.last().files
        assertEquals(listOf("a file", "b"), files.map { it.path })
        val a = requireNotNull(ReviewComment.select(files[0], "Turn 1", 4, 3)).copy(text = "fix")
        assertEquals("Lines 42–43", a.range)
        assertNull(ReviewComment.select(files[0], "Turn 1", 3, 6))
        val b = requireNotNull(ReviewComment.select(files[1], "Turn 1", 1, 1)).copy(text = "restore")
        val prompt = requireNotNull(ReviewComment.prompt(listOf(a, b)))
        assertTrue(prompt.contains("42 + one") && prompt.contains("old 1 - gone"))
        assertFalse(prompt.contains("later"))
        assertNull(ReviewComment.prompt(List(33) { a }))
        assertNull(ReviewComment.prompt(emptyList()))
    }

    @Test fun fallbackExcludesRejectedEdits() {
        val tool = EntryKind.ToolEntry("a", listOf(ToolContent.Diff("a", "x", "y"), ToolContent.Diff("a", "y", "z")),
            status = ToolStatus.COMPLETED, title = "edit")
        val turns = ReviewTurn.history(listOf(Entry(1, tool), Entry(2, tool.copy(status = ToolStatus.FAILED)),
            Entry(3, EntryKind.TurnEntry(1, TurnEnd.DONE))))
        assertTrue(turns.single().reportedEdits)
        assertEquals(2, turns.single().changes.files.single().added)
    }

    @Test fun latestPromptLabelsTheTurnAndEmptyPatchOverridesToolEdits() {
        val tool = EntryKind.ToolEntry("a", listOf(ToolContent.Diff("a", "x", "y")), status = ToolStatus.COMPLETED, title = "edit")
        val entries = listOf(Entry(1, EntryKind.User("First request")), Entry(2, tool), Entry(3, EntryKind.User("Undo that")))
        val summary = EntryKind.TurnEntry(1, TurnEnd.DONE, patch = "")
        val turn = ReviewTurn.history(entries + Entry(4, summary), only = 4).single()
        assertEquals("Undo that", turn.title)
        assertFalse(turn.reportedEdits)
        assertEquals("No changes in this turn", turn.attribution)
        assertEquals("Turn diff unavailable", ReviewTurn.history(listOf(Entry(4, summary.copy(patch = null)))).single().attribution)
        assertTrue(turn.files.isEmpty())
        assertEquals("a", ReviewTurn.history(entries + Entry(4, summary.copy(patch = null))).single().files.single().path)
    }

    @Test fun metadataOnlyFilesAndQuotedPaths() {
        val patch = """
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
        """.trimIndent()
        val turn = ReviewTurn.history(listOf(Entry(1, EntryKind.TurnEntry(1, TurnEnd.DONE, patch = patch)))).single()
        val name = "tab\té\"\\.rs"
        assertEquals(listOf("a file", "after\tname", name, "imgé.png", "old", "empty"), turn.files.map { it.path })
        assertEquals(listOf("modified", "renamed", "modified", "modified", "deleted", "added"), turn.changes.files.map { it.status })
        assertEquals("before", turn.changes.files[1].oldPath)
        assertEquals(DiffShown.BINARY, turn.files[3].shown)
        assertNull(turn.changes.files[3].added)
        assertEquals(5, turn.files.count { it.lines.isEmpty() && it.note != null })
        assertTrue(turn.files[5].note.orEmpty().contains("empty"))
        val comment = requireNotNull(ReviewComment.select(turn.files[2], "Turn 1", 2, 2)).copy(text = "Fix")
        assertTrue(ReviewComment.prompt(listOf(comment)).orEmpty().contains("\n$name · Turn 1 · Line 1"))
    }

    @Test fun malformedQuotedPathDoesNotMisattributeCode() {
        val patch = """
            diff --git a/valid b/valid
            old mode 100644
            new mode 100755
            diff --git a/bad b/bad
            --- a/bad
            +++ "b/\777"
            @@ -1 +1 @@
            -before
            +after
        """.trimIndent()
        val turn = ReviewTurn.history(listOf(Entry(1, EntryKind.TurnEntry(1, TurnEnd.DONE, patch = patch)))).single()
        assertEquals(listOf("valid"), turn.files.map { it.path })
        assertTrue(turn.files.single().truncated && turn.files.single().lines.isEmpty())
    }

    @Test fun unifiedPatchCountsLinesBeforeStartingTheNextFile() {
        val patch = """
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
        """.trimIndent()
        val turn = ReviewTurn.history(listOf(Entry(1, EntryKind.TurnEntry(1, TurnEnd.DONE, patch = patch)))).single()
        assertFalse(turn.files.any { it.truncated })
        assertEquals(listOf("first", "next\tfile", "last"), turn.files.map { it.path })
        assertEquals(listOf("modified", "added", "deleted"), turn.changes.files.map { it.status })
        assertEquals(listOf("HUNK", "CONTEXT", "REMOVED", "META", "ADDED", "META"), turn.files[0].lines.map { it.kind.name })
        assertEquals("++ new heading", turn.files[0].lines[4].text)
        val note = requireNotNull(ReviewComment.select(turn.files[1], "Turn 1", 1, 1))
        assertEquals("next\tfile · Turn 1 · Line 1\n    1 + second", note.quote)
        assertEquals(9, turn.files[2].lines.last().old)
    }
}
