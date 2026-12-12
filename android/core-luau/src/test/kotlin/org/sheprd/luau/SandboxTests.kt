package org.sheprd.luau

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** What an agent's component cannot do, whatever it tries. */
class SandboxTests {
    private fun error(source: String): String =
        assertThrows(ComponentException::class.java) { Component.load(source).use { it.view() } }.message.orEmpty()

    private fun assertFails(expected: String, source: String) = error(source).let { assertTrue(it, expected in it) }

    private fun drawing(tree: String, before: String = "") =
        "local ui = require(\"@sheprd/ui\")\n$before\nreturn sheprd.mod { view = function() return $tree end }"

    @Test(timeout = 20_000)
    fun endlessLoopsEnd() {
        assertFails("instruction budget", "while true do end")
        assertFails("instruction budget", drawing("(function() while true do end end)()"))
        // Catching the error does not buy a fresh budget.
        assertFails("instruction budget", "while true do pcall(function() while true do end end) end")
        assertFails("stack overflow", "local function f() return f() end f()")
        // A pattern that backtracks runs its checks in native code.
        assertFails("instruction budget", "string.find(string.rep('a', 60), string.rep('a-', 30) .. 'b')")
    }

    @Test(timeout = 20_000)
    fun aFewSlowCallsEndToo() {
        val limits = Limits(milliseconds = 200)
        val slow = "local s = string.rep('x', 1000000) for i = 1, 390000 do string.find(s, 'y', 1, true) end"
        val error = assertThrows(ComponentException::class.java) { Component.load(slow, limits) }
        assertTrue(error.message, "too long" in error.message.orEmpty())
    }

    @Test(timeout = 20_000)
    fun oneLongSearchIsRefused() {
        val texts = "local a = string.rep('a', 900000) local b = string.rep('a', 400000) .. 'b' "
        assertFails("too much text", texts + "string.find(a, b, 1, true)")
        assertFails("too much text", texts + "a:split(b)")
        Component.load(drawing("ui.text('ok')", "assert(('a-b'):find('-', 1, true) == 2 and #('a,b'):split() == 2)")).close()
    }

    @Test(timeout = 20_000)
    fun memoryIsBounded() {
        assertFails("memory", "local t = {} for i = 1, 1e9 do t[i] = string.rep('x', 10000) .. i end")
        assertFails("memory", "string.rep('x', 100000000)")
        assertFails("memory", "buffer.create(100000000)")
        assertFails("memory", "table.create(10000000, 1)")
        val bomb = "local s = 'x' while true do pcall(function() s = s .. s end) end"
        // The loop itself needs memory for each closure.
        assertFails("memory", bomb)
    }

    @Test
    fun eachCallHasItsOwnBudget() {
        val source = drawing("ui.text(tostring(n))", "n = 0")
            .replace("view =", "update = function() for i = 1, 300000 do n += 1 end end, view =")
        Component.load(source).use { component ->
            repeat(5) { component.updateJson(JsonNull) }
            assertEquals(JsonPrimitive("1500000"), component.viewJson().jsonObject["text"])
        }
    }

    @Test
    fun garbageFromEarlierCallsDoesNotCountAgainstALaterOne() {
        val source = drawing("ui.text('ok')").replace("view =", "update = function() local s = string.rep('x', 900000) .. 'y' end, view =")
        Component.load(source).use { component -> repeat(50) { component.updateJson(JsonNull) } }
    }

    @Test(timeout = 20_000)
    fun deepNestingIsRefused() {
        onWorkerStack {
            error("return " + "(".repeat(5_000) + "1" + ")".repeat(5_000))
            error("local t = " + "{".repeat(5_000) + "}".repeat(5_000))
            error("return " + "-".repeat(3).plus(" ").repeat(5_000) + "1")
            error("local function f(n) return 1 + f(n + 1) end f(1)")
            error("local t = {} for i = 1, 100000 do t = { t } end return sheprd.mod { view = function() return t end }")
            error(drawing("ui.button { label = 'x', msg = t }", "local t = {} for i = 1, 1000 do t = { t } end"))
            error(drawing("ui.button { label = 'x', msg = t }", "local t = {} t.t = t"))
        }
    }

    @Test
    fun globalsThatReachOutAreGone() {
        val gone = listOf(
            "collectgarbage", "gcinfo", "getfenv", "loadstring", "newproxy", "print", "setfenv",
            "os", "io", "debug", "coroutine", "package", "dofile", "loadfile", "load",
        )
        val checks = gone.joinToString("\n") { "assert($it == nil, \"$it\")" }
        Component.load(drawing("nil", checks)).close()
        assertFails("@sheprd/ui", "require('fs')")
    }

    @Test
    fun theKitAndTheLibrariesAreSealed() {
        val source = """
            local ui = require("@sheprd/ui")
            assert(not pcall(function() ui.text = nil end))
            assert(not pcall(function() sheprd.mod = nil end))
            assert(not pcall(function() string.find = nil end))
            assert(not pcall(function() getmetatable("").__index = nil end))
            assert(not pcall(function() rawset(string, "find", nil) end))
            function shown() return "its own globals work" end
            return sheprd.mod { view = function() return ui.text(shown()) end }
        """
        Component.load(source).use { assertEquals(JsonPrimitive("its own globals work"), it.viewJson().jsonObject["text"]) }
    }

    @Test
    fun bytecodeIsReadAsText() {
        // A real chunk's first bytes: a version, then its string count.
        error("\u0006\u0003\u0001x")
        error("\u0000")
    }

    @Test
    fun errorsSayWhere() {
        assertTrue(error("local a = 1\nerror('boom')").startsWith("main.luau:2: boom"))
        assertTrue(error("local = 1").startsWith("main.luau:1:"))
        assertFails("sheprd.mod", "return 1")
        assertEquals("view.metric.value: expected a string", error(drawing("ui.metric { label = 'x' }")))
        // An error value's own `tostring` is not run.
        assertEquals("the component raised a table", error("error(setmetatable({}, { __tostring = function() while true do end end }))"))
        assertTrue(error("error(string.rep('x', 100000))").length <= 2048)
    }

    @Test
    fun theClockIsTheUnixTime() {
        Component.load(drawing("ui.text(tostring(sheprd.now()))")).use { component ->
            val shown = (component.view() as Node.Text).text.toDouble()
            assertEquals(System.currentTimeMillis() / 1000.0, shown, 5.0)
        }
    }

    @Test
    fun aClosedComponentIsNotUsed() {
        val component = Component.load(drawing("nil"))
        component.close()
        component.close()
        assertThrows(IllegalStateException::class.java) { component.view() }
    }

    /** Runs [body] on a thread with the worker's stack, as components do. */
    private fun onWorkerStack(body: () -> Unit) {
        var failure: Throwable? = null
        Thread(null, { runCatching(body).onFailure { failure = it } }, "test", ComponentWorker.STACK).apply {
            start()
            join()
        }
        failure?.let { throw it }
    }
}
