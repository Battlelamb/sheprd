package org.sheprd.luau

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class WireTests {
    @Test
    fun valuesSurviveTheVm() {
        val source = """
            local ui = require("@sheprd/ui")
            local held
            return sheprd.mod {
              update = function(_, msg) held = msg end,
              view = function() return ui.button { label = "x", msg = held } end,
            }
        """
        Component.load(source).use { component ->
            for (text in listOf(
                "true", "false", "0", "-3", "1.5", "1e300", "9007199254740992", "\"\"", "\"é 🐑 \\\"\\n\"",
                "[]", "[1,[2,[]]]", "{\"a\":{\"b\":[true,1.25,\"c\"]}}", "\"true\"", "\"12\"",
            )) {
                val value = Json.parseToJsonElement(text)
                component.updateJson(value)
                assertEquals(text, Wire.decode(Wire.encode(value)), (component.view() as Node.Button).msg)
            }
        }
    }

    @Test
    fun aMessageThatEndsEarlyIsRefused() {
        val whole = Wire.encode(JsonArray(listOf(JsonPrimitive("abc"), JsonPrimitive(2))))
        for (end in 0 until whole.size) {
            assertThrows("$end bytes", Exception::class.java) { Wire.decode(whole.copyOf(end)) }
        }
    }
}
