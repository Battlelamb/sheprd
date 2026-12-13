package org.sheprd.model

import kotlinx.serialization.encodeToString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.Home.PullRequest.Tone

class MorningRecapTests {
    private val ready = Home.PullRequest(1, "https://github.com/org/repo/pull/1", Tone.READY)
    private val changed = requireNotNull(MorningRecap.item(ready.copy(tone = Tone.ATTENTION), null))
    private val initial = requireNotNull(MorningRecap.item(ready, null))

    @Test fun onlyChangedActionableBadgesAfterFourHours() {
        val items = listOf(changed)
        val away = MorningRecap().leave(10, listOf(initial))
        assertTrue(MorningRecap().resume(15000).changes(items, 15000).isEmpty())
        assertTrue(away.resume(14409).changes(items, 15000).isEmpty())
        val restored = SheprdJson.decodeFromString<MorningRecap>(SheprdJson.encodeToString(away))
        val back = restored.resume(14410)
        assertEquals(items, back.changes(listOf(initial, changed, changed), 14410))
        assertTrue(back.changes(items + changed.copy(desktopSeen = 1000), 14410).isEmpty())
        assertTrue(back.changes(items, 16000).isEmpty())
        assertEquals(items, back.present(items).changes(items, 16000))
        assertNull(MorningRecap.item(ready.copy(tone = Tone.MERGED), null))
        assertNull(MorningRecap.item(ready.copy(number = 2), null))
    }

    @Test fun shortReturnsAndSnoozeDoNotReplayEarly() {
        val items = listOf(changed)
        val back = MorningRecap().leave(1, emptyList()).resume(15000).present(items)
        val brief = back.leave(15000, items).resume(15001)
        assertTrue(brief.animated)
        val later = brief.present(items, opened = true).later(15001).leave(15001, items)
        assertTrue(later.resume(29400).changes(items, 29400).isEmpty())
        val due = later.resume(29401)
        assertEquals(items, due.changes(items, 29401))
        assertFalse(due.seen || due.animated)
    }
}
