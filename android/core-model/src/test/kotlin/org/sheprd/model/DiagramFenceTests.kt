package org.sheprd.model

import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DiagramFenceTests {
    private fun fence(text: String): MarkdownBlock.Code =
        AgentMessage.parse(text).parts.filterIsInstance<AgentMessage.Part.Markdown>()
            .flatMap { it.blocks }.filterIsInstance<MarkdownBlock.Code>().single()

    @Test
    fun closedMermaidAndDotFencesDraw() {
        assertTrue(DiagramFence.draws(fence("Here:\n```mermaid\ngraph LR\n  a --> b\n```\nDone")))
        assertTrue(DiagramFence.draws(fence("```Mermaid\ngraph LR\n  a --> b\n```")))
        for (language in listOf("dot", "graphviz", "gv")) {
            assertTrue(language, DiagramFence.draws(fence("```$language\ndigraph { a -> b }\n```")))
        }
        assertFalse(DiagramFence.draws(fence("```text\ngraph LR\n```")))
        assertFalse(DiagramFence.draws(fence("```\ngraph LR\n```")))
        assertFalse(DiagramFence.draws(fence("```mermaid\n   \n```")))
    }

    @Test
    fun aStreamingFenceStaysCodeUntilItCloses() {
        val message = "```mermaid\ngraph LR\n  a --> b\n```"
        for (end in "```mermaid\n".length until message.length) {
            assertFalse("after $end characters", DiagramFence.draws(fence(message.take(end))))
        }
        assertTrue(DiagramFence.draws(fence(message)))
    }

    @Test
    fun aFencePastTheCapStaysCode() {
        val long = "graph TD\n" + "  a --> b\n".repeat(DiagramFence.MAX_SOURCE / 10 + 1)
        assertFalse(DiagramFence.draws(fence("```mermaid\n$long```")))
    }

    @Test
    fun theRequestNamesTheFenceAndPalette() {
        val request = SheprdJson.parseToJsonElement(
            DiagramFence.request(fence("```dot\ndigraph { a -> b }\n```"), dark = true),
        ).jsonObject
        assertEquals("diagram", request["call"]!!.jsonPrimitive.content)
        assertEquals("dot", request["language"]!!.jsonPrimitive.content)
        assertEquals("digraph { a -> b }", request["source"]!!.jsonPrimitive.content)
        assertTrue(request["dark"]!!.jsonPrimitive.boolean)
    }

    @Test
    fun anAnswerIsADrawingOrCode() {
        val drawn = DiagramFence.drawn("""{"ok":{"svg":"<svg width=\"10\"></svg>","width":120.0,"height":60}}""")
        assertEquals(DiagramFence.Drawn("<svg width=\"10\"></svg>", 120f, 60f), drawn)
        assertTrue(DiagramFence.page(drawn!!).contains("<svg width=\"10\"></svg>"))
        assertNull(DiagramFence.drawn("""{"error":{"kind":"diagram"}}"""))
        assertNull(DiagramFence.drawn("""{"error":{"kind":"unavailable","message":"not bundled"}}"""))
        assertNull(DiagramFence.drawn("""{"ok":{"svg":"<svg/>","width":0,"height":60}}"""))
        assertNull(DiagramFence.drawn("not json"))
    }
}
