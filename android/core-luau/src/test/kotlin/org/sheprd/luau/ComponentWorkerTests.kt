package org.sheprd.luau

import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlinx.serialization.json.JsonPrimitive
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ComponentWorkerTests {
    private val outcomes = LinkedBlockingQueue<Any>()
    private val answered = LinkedBlockingQueue<Boolean>()
    private val sent = LinkedBlockingQueue<String>()
    private val worker = ComponentWorker<String>(
        onShown = { owner, run, shown, answers ->
            // First, as a test reads it once the outcome is there.
            answered.add(answers)
            outcomes.add(Triple(owner, run, shown))
        },
        onSent = { _, _, text -> sent.add(text) },
    )

    @After
    fun close() = worker.close()

    private fun next(): Any? = outcomes.poll(10, TimeUnit.SECONDS)

    private fun text(outcome: Any?): String = (((outcome as Triple<*, *, *>).third as Shown.Drawn).tree as Node.Text).text

    private val counter = """
        local ui = require("@sheprd/ui")
        return sheprd.mod {
          init = function() return { n = 0 } end,
          update = function(state, msg)
            if msg == "send" then return state, { sheprd.send("one"), sheprd.send("two") } end
            if msg == "later" then return state, { sheprd.timer(1, "fired"), sheprd.timer(1, "spare") } end
            if msg == "fired" then state.n += 10 return state, { sheprd.send("from a timer") } end
            if msg == "spare" then state.n += 100 return state end
            if msg == "boom" then error("boom") end
            state.n += 1
          end,
          view = function(state) return ui.text(tostring(state.n)) end,
        }
    """

    @Test
    fun aTapUpdatesAndSendsOnce() {
        worker.load("a", 1, counter)
        assertEquals("0", text(next()))
        worker.send("a", JsonPrimitive("add"))
        assertEquals("1", text(next()))
        worker.send("a", JsonPrimitive("send"))
        assertEquals("1", text(next()))
        assertEquals("The component sent a result: \"one\"", sent.poll(1, TimeUnit.SECONDS))
        assertTrue(sent.isEmpty())
    }

    @Test
    fun oneTimerWaitsAndCannotSend() {
        worker.load("a", 1, counter)
        next()
        worker.send("a", JsonPrimitive("later"))
        assertEquals("0", text(next()))
        assertEquals("10", text(next()))
        assertEquals("only the timer's view answers nothing", listOf(true, true, false), answered.toList())
        assertNull(outcomes.poll(1500, TimeUnit.MILLISECONDS))
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aDroppedOrReloadedComponentLosesItsTimer() {
        worker.load("a", 1, counter)
        next()
        worker.send("a", JsonPrimitive("later"))
        next()
        worker.load("a", 2, counter)
        assertEquals("0", text(next()))
        worker.send("a", JsonPrimitive("later"))
        next()
        worker.drop("a")
        worker.send("a", JsonPrimitive("add"))
        assertNull(outcomes.poll(1500, TimeUnit.MILLISECONDS))
    }

    @Test
    fun aFailureStopsItUntilItRunsAgain() {
        worker.load("a", 1, counter)
        next()
        worker.send("a", JsonPrimitive("boom"))
        val failed = (next() as Triple<*, *, *>).third as Shown.Failed
        assertTrue(failed.error, failed.error.startsWith("main.luau:10: boom"))
        worker.send("a", JsonPrimitive("add"))
        worker.load("a", 2, counter)
        assertEquals("0", text(next()))
    }

    @Test
    fun theSeventeenthPausesTheOldest() {
        repeat(ComponentWorker.MAX_RUNNING) { worker.load("$it", it.toLong(), counter) }
        repeat(ComponentWorker.MAX_RUNNING) { next() }
        worker.load("last", 99, counter)
        assertEquals(Triple("0", 0L, Shown.Paused), next())
        assertEquals("last", (next() as Triple<*, *, *>).first)
        worker.send("0", JsonPrimitive("add"))
        worker.send("1", JsonPrimitive("add"))
        assertEquals("1", (next() as Triple<*, *, *>).first)
    }

    @Test
    fun aTimerWaitsUntilItsChatShows() {
        worker.load("a", 1, counter)
        next()
        worker.show { it != "a" }
        worker.send("a", JsonPrimitive("later"))
        assertEquals("0", text(next()))
        assertNull(outcomes.poll(1500, TimeUnit.MILLISECONDS))
        // A tap still works, and leaves it the one timer it has.
        worker.send("a", JsonPrimitive("later"))
        assertEquals("0", text(next()))
        worker.show { true }
        assertEquals("10", text(next()))
        assertNull(outcomes.poll(1500, TimeUnit.MILLISECONDS))
    }

    @Test
    fun timersCannotKeepAComponentRunning() {
        val most = 300_000_000L
        val views = LinkedBlockingQueue<Long>()
        ComponentWorker<String>(
            onShown = { _, _, shown, _ ->
                assertTrue("$shown", shown is Shown.Drawn)
                views.add(System.nanoTime())
            },
            onSent = { _, _, _ -> },
            maxUntouched = most,
        ).use { worker ->
            // Works for a while each time, and always sets another timer.
            worker.load(
                "a", 1,
                """
                local text = string.rep("x", 100000)
                return sheprd.mod {
                  update = function(state, msg)
                    if msg == "tick" then for _ = 1, 400 do text:upper() end end
                    return state, { sheprd.timer(1, "tick") }
                  end,
                  view = function() return nil end,
                }
                """,
            )
            worker.send("a", JsonPrimitive("go"))
            repeat(3) { assertTrue(views.poll(10, TimeUnit.SECONDS) != null) }
            var ticks = 1
            while (views.poll(3, TimeUnit.SECONDS) != null) {
                ticks += 1
                assertTrue("it never stopped", ticks < 60)
            }
            // It is still there: a tap answers, and its timers run again.
            worker.send("a", JsonPrimitive("go"))
            repeat(2) { assertTrue(views.poll(10, TimeUnit.SECONDS) != null) }
        }
    }
}
