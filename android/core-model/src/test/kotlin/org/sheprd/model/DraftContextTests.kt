package org.sheprd.model

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import org.junit.Assert.*
import org.junit.Test

class DraftContextTests {
    private val quote = DraftContext("studio", "w", "session", DraftContext.Kind.FILE,
        "a.ts", "Studio", branch = "fix", checkout = "opaque", path = "src/a.ts",
        revision = "private-id", first = 3, last = 4, text = "a\nb")

    @Test fun tokenConsumesOnlyItsRange() {
        val text = "🪐 fix @foo then test"
        val match = requireNotNull(ContextTrigger.detect(text, "🪐 fix @foo".length))
        assertEquals("🪐 fix  then test", match.removing(text))
        assertNull(match.removing("🪐 fix @bar then test"))
        assertTrue(requireNotNull(ContextTrigger.detect("#18", 3)).pull)
        listOf("name@host", "` @path", "```swift\n@no", "~~~\n#18", "x#1").forEach {
            assertNull(ContextTrigger.detect(it, it.length))
        }
    }

    @Test fun exactPreviewAndRoundTrip() {
        assertEquals(quote, Json.decodeFromString<DraftContext>(Json.encodeToString(quote)))
        assertEquals("why?\n\nFile · Studio · fix · src/a.ts 3–4\n> a\n> b", DraftContext.message("why?", listOf(quote)))
        assertEquals("unchanged", DraftContext.message("unchanged", emptyList()))
    }

    @Test fun destinationAndBudgets() {
        fun valid(items: List<DraftContext>, device: String = "studio", epoch: String = "session") =
            runCatching { DraftContext.validate(items, device, epoch) }.isSuccess
        assertFalse(valid(listOf(quote), device = "laptop"))
        assertFalse(valid(listOf(quote), epoch = "reused"))
        assertFalse(valid(List(9) { quote }))
        val full = quote.copy(text = "β".repeat(4096))
        assertTrue(valid(List(4) { full }))
        assertFalse(valid(List(5) { full }))
        assertFalse(valid(listOf(full.copy(text = full.text + "x"))))
    }
}
