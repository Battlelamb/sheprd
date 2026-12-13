package org.sheprd.github

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.*
import org.junit.Test
import org.sheprd.model.DiffLine
import org.sheprd.model.GitPullHandoff
import org.sheprd.model.SheprdJson

class ReviewDraftTests {
    private val fixture = checkNotNull(javaClass.getResourceAsStream("/hosted_review.json")).bufferedReader().use { it.readText() }
    private val target = GitHubPullSummary(owner = "lumen", repo = "hourglass", number = 84,
        title = "Timer", url = "https://github.com/lumen/hourglass/pull/84")
    private fun sample(text: String = fixture) = HostedReview(target, SheprdJson.parseToJsonElement(text).jsonObject)

    @Test fun receiptPinsBothSides() {
        val pr = sample()
        fun receipt(url: String) = GitPullHandoff("github", "github.com", "lumen/hourglass", "sol/hourglass",
            84, url, "main", "fix/timer", pr.baseOid, pr.head, "local-timer", "nia")
        val linked = receipt(target.url)
        val route = target.copy(publication = linked)
        val restored = SheprdJson.decodeFromString<GitHubPullSummary>(SheprdJson.encodeToString(route))
        assertEquals(linked, restored.publication)
        val fromRoute = HostedReview(restored, pr.snapshot)
        assertTrue(checkNotNull(restored.publication).matches(fromRoute))
        assertNull(ReviewSnapshot(fromRoute, emptyMap()).target.publication)
        assertTrue(linked.matches(pr))
        assertFalse(receipt(target.url + "0").matches(pr))
        assertFalse(receipt(target.url.replace("github.com", "github.com@other.org")).matches(pr))
        for ((from, to) in listOf("sol/hourglass" to "other/hourglass", "01234567" to "fedcba98",
            "fix/timer" to "Fix/timer", "nia" to "other", "b713e8a" to "0000000")) {
            val moved = sample(fixture.replace(from, to))
            assertFalse(linked.matches(moved))
            assertFalse(moved.permits(ReviewAction.Publish(Verdict.APPROVE, "", emptyList()), pr))
        }
    }

    @Test fun leaseEditsAndPhoneFeedbackSurviveFirstRestore() {
        val pr = sample()
        val line = InlineComment("clock.ts", "RIGHT", 42, "Original")
        val disk = ReviewDraft(pr.viewer, pr.id, pr.revision, listOf(line), emptyList(), "Phone", true)
        val empty = disk.copy(notes = emptyList(), summary = "", uncertain = false)
        assertEquals(disk, empty.restoring(disk, pr))
        val live = empty.copy(notes = listOf(line.copy(body = "Different")), summary = "Session")
        val combined = checkNotNull(live.restoring(disk, pr))
        assertEquals("Phone\n\nSession", combined.summary)
        assertEquals(live.notes, combined.notes)
        assertEquals(listOf(Orphan(line, pr.head)), combined.stale)
        assertTrue(combined.uncertain)
        assertEquals(live, live.restoring(disk.copy(viewer = "other"), pr))
        assertEquals(live, live.restoring(disk.copy(pull = "other"), pr))
        assertNull(live.restoring(disk, sample(fixture.replace("U1", "U2"))))
        val moved = sample(fixture.replace("01234567", "fedcba98"))
        val next = checkNotNull(live.restoring(live, moved))
        assertTrue(next.notes.isEmpty())
        assertEquals(live.summary, next.summary)
        assertEquals(live.notes.single(), next.stale.single().note)
    }

    @Test fun savedPatchAndDraftStayScoped() {
        val pr = sample()
        val snap = ReviewSnapshot(pr, mapOf("clock.ts" to listOf(DiffLine(new = 42, text = "code"))))
        val cached = SheprdJson.decodeFromString<ReviewSnapshot>(SheprdJson.encodeToString(snap))
        assertEquals(snap.files, cached.files)
        assertNull(cached.restore(target, "wrong"))
        assertNull(cached.restore(target.copy(number = 21), "nia"))
        assertTrue(checkNotNull(cached.restore(target, "nia")).matchesRevision(pr))
        val note = InlineComment("clock.ts", "RIGHT", 42, "Keep this text")
        val draft = ReviewDraft(pr.viewer, pr.id, pr.revision, listOf(note), emptyList(), "Test", true)
        val saved = SheprdJson.decodeFromString<ReviewDraft>(SheprdJson.encodeToString(draft))
        assertNull(saved.reconcile(sample(fixture.replace("U1", "other"))))
        val moved = sample(fixture.replace("01234567", "fedcba98"))
        val stale = checkNotNull(saved.reconcile(moved))
        assertTrue(stale.notes.isEmpty() && stale.uncertain)
        val old = stale.stale.single()
        val anchor = note.copy(line = 48, body = "")
        assertNull(stale.attach(old, anchor, pr))
        assertNull(stale.copy(notes = listOf(anchor)).attach(old, anchor, moved))
        val next = checkNotNull(stale.attach(old, anchor, moved))
        assertEquals(note.copy(line = 48), next.notes.single())
        assertTrue(next.stale.isEmpty())
        assertNull(next.attach(old, anchor, moved))
    }
}
