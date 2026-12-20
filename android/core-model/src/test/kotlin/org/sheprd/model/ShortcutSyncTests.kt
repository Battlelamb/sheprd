package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ShortcutSyncTests {
    private val now = 1_000_000L
    private fun list(vararg items: Pair<String, String>, at: Long) =
        TextShortcuts(items.mapIndexed { i, (t, x) -> TextShortcut("id-$i", t, x) }, at)

    @Test
    fun wireUsesTitleAndTextAndReadsLegacyKeys() {
        val json = SheprdJson.encodeToString(TextShortcuts.serializer(), list(";c" to "continue", at = 5))
        assertTrue(json, json.contains("\"title\":\";c\"") && json.contains("\"text\":\"continue\""))
        val legacy = SheprdJson.decodeFromString(
            TextShortcuts.serializer(),
            """{"shortcuts":[{"id":"a","trigger":";c","expansion":"go"}],"updated_ms":3}""",
        )
        assertEquals(TextShortcut("a", ";c", "go"), legacy.shortcuts.single())
        val untitled = SheprdJson.decodeFromString(
            TextShortcuts.serializer(),
            """{"shortcuts":[{"id":"a","text":"go"}],"updated_ms":3}""",
        )
        assertEquals("", untitled.shortcuts.single().trigger)
        assertEquals("go" to null, untitled.expandWithMatch("go"))
    }

    @Test
    fun fetchesNewerCopyAndOffersOlder() {
        val sync = ShortcutSync(list(";a" to "alpha", at = 100))
        assertEquals(listOf<ShortcutSync.Action>(ShortcutSync.Action.Fetch("mac")), sync.home(200, "mac", now))
        val remote = list(";b" to "beta", at = 200)
        assertEquals(emptyList<ShortcutSync.Action>(), sync.fetched(remote, "mac", now))
        assertEquals(remote, sync.local)
        // Same report again: nothing more to do.
        assertEquals(emptyList<ShortcutSync.Action>(), sync.home(200, "mac", now))
        // An older computer is offered the copy kept here.
        assertEquals(listOf<ShortcutSync.Action>(ShortcutSync.Action.Offer(remote, "pc")), sync.home(50, "pc", now))
    }

    @Test
    fun localEditIsOfferedToOnlineComputers() {
        val sync = ShortcutSync(list(";a" to "alpha", at = 100))
        sync.home(100, "mac", now)
        val actions = sync.edit(listOf(TextShortcut("x", ";x", "ex")), now = now)
        val offer = actions.single() as ShortcutSync.Action.Offer
        assertEquals("mac", offer.device)
        assertEquals(now, offer.copy.updatedMs)
        assertEquals(emptyList<ShortcutSync.Action>(), sync.answered(offer.copy, offer.copy, "mac", now))
    }

    @Test
    fun ignoresImplausibleFutureTimes() {
        val sync = ShortcutSync(list(";a" to "alpha", at = 100))
        assertEquals(emptyList<ShortcutSync.Action>(), sync.home(now + ShortcutSync.MAX_AHEAD_MS + 1, "mac", now))
    }

    @Test
    fun boundedDropsUnusableShortcuts() {
        val bounded = TextShortcuts(
            listOf(
                TextShortcut("bad id", "t", "x"),
                TextShortcut("a", "  two\n words ", "keep"),
                TextShortcut("a", "dup", "dup"),
                TextShortcut("b", "blank", "   "),
            ),
            1,
        ).bounded()
        assertEquals(listOf(TextShortcut("a", "two words", "keep")), bounded.shortcuts)
    }

    @Test
    fun defaultsAreValidUneditedAndMergeMissingOnly() {
        val defaults = TextShortcuts.DEFAULTS
        assertEquals(0L, defaults.updatedMs)
        assertEquals(10, defaults.shortcuts.size)
        assertEquals(defaults.shortcuts, defaults.bounded().shortcuts)
        assertEquals("Review agent", defaults.shortcuts.first().trigger)
        assertTrue(defaults.shortcuts.all { it.isUsable && !it.isReserved })

        // Any edited computer copy replaces unedited defaults.
        val sync = ShortcutSync(defaults)
        assertEquals(emptyList<ShortcutSync.Action>(), sync.home(0L, "mac", now))
        assertEquals(listOf(ShortcutSync.Action.Fetch("mac")), sync.home(5L, "mac", now))
        val cleared = TextShortcuts(emptyList(), updatedMs = 5L)
        sync.fetched(cleared, "mac", now)
        assertEquals(cleared, sync.local)

        // Adding defaults merges only missing entries and keeps existing customisations.
        val customProceed = TextShortcut(
            id = "6F1C2B0E-3A4D-4E5F-8A9B-0C1D2E3F4A5B",
            trigger = "Proceed",
            expansion = "Custom proceed",
            uses = 4L,
            pinned = true,
        )
        val custom = TextShortcut("custom-1", "Mine", "Do mine", uses = 2L)
        val existing = TextShortcuts(listOf(customProceed, custom), updatedMs = 10L)
        assertEquals(TextShortcut.DEFAULTS.size - 1, existing.missingDefaults().size)
        val merged = existing.addingDefaults(nowMs = 20L)
        assertEquals(20L, merged.updatedMs)
        assertEquals(existing.shortcuts.size + existing.missingDefaults().size, merged.shortcuts.size)
        assertEquals(customProceed, merged.shortcuts.first())
        assertTrue(merged.missingDefaults().isEmpty())

        // Respects MAX_COUNT when nearly full.
        val nearlyFull = TextShortcuts(
            (0 until TextShortcuts.MAX_COUNT - 2).map { TextShortcut("u$it", "", "go") },
            updatedMs = 10L,
        )
        assertEquals(TextShortcuts.MAX_COUNT, nearlyFull.addingDefaults(nowMs = 30L).shortcuts.size)
    }
}
