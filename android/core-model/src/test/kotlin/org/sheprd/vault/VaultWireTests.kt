package org.sheprd.vault

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/** The vault phone API examples shared with Rust and iOS (`Fixtures/vault/wire-v1.json`). */
class VaultWireTests {
    private val fixture: JsonObject by lazy {
        val path = "ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/vault/wire-v1.json"
        val file = listOf(File("../../$path"), File("../$path"), File(path)).firstOrNull { it.exists() }
            ?: error("$path not found from ${File(".").absolutePath}")
        Json.parseToJsonElement(file.readText()).jsonObject
    }

    private fun example(name: String): JsonElement = fixture[name] ?: error("No $name in the fixture")

    private fun text(name: String) = example(name).toString()

    @Test
    fun requestsDecodeWithEveryField() {
        val requests = VaultWire.decodeRequests(text("requests_response")).requests
        assertEquals(2, requests.size)
        val first = requests[0]
        assertEquals("rq-7d1c9e2a4b6f0835", first.id)
        assertEquals("p-12", first.pane)
        assertEquals("w3", first.workspace)
        assertEquals("Studio", first.computer)
        assertEquals("/home/user/code/app", first.worktree)
        assertEquals("https://github.com/org/app", first.repository)
        assertEquals("STRIPE_TEST_KEY", first.key)
        assertEquals("env-file:.env.test.local", first.dest)
        assertEquals("Provide STRIPE_TEST_KEY", first.title)
        assertEquals("Run webhook tests", first.reason)
        assertEquals(VaultRequestSource.CHAT, first.source)
        assertEquals(1765200000L, first.created)
        assertEquals(VaultTarget.workspace("w3"), first.target)

        val second = requests[1]
        assertNull(second.workspace)
        assertNull(second.worktree)
        assertNull(second.repository)
        assertEquals("", second.reason)
        assertEquals(VaultRequestSource.COMMAND, second.source)
        assertEquals(VaultTarget.computer(), second.target)
    }

    @Test
    fun deliverRequestDecodesAndEncodesToTheSameJson() {
        val body = VaultWire.json.decodeFromString(VaultDeliverRequest.serializer(), text("deliver_request"))
        assertEquals(listOf("STRIPE_TEST_KEY", "DEPLOY_KEY", "OPENAI_API_KEY"), body.items.map { it.name })
        assertEquals("rq-7d1c9e2a4b6f0835", body.items[0].request)
        assertFalse(body.items[0].allowTracked)
        assertTrue(body.items[1].allowTracked)
        assertEquals("-----BEGIN EXAMPLE-----\nnot real\n-----END EXAMPLE-----\n", body.items[1].value)
        assertEquals(VaultTarget.computer(), body.items[2].target)

        val encoded = Json.parseToJsonElement(VaultWire.encodeDeliver(body))
        assertEquals(example("deliver_request"), encoded)
    }

    @Test
    fun builtDeliverItemsEncodeLikeTheFixture() {
        val request = VaultWire.decodeRequests(text("requests_response")).requests[0]
        val items = listOf(
            VaultDeliverItem("STRIPE_TEST_KEY", "not-a-real-secret", request.target, request.dest, request = request.id),
            VaultDeliverItem(
                "DEPLOY_KEY",
                "-----BEGIN EXAMPLE-----\nnot real\n-----END EXAMPLE-----\n",
                VaultTarget.workspace("w3"),
                "file:.secrets/deploy_key",
                allowTracked = true,
            ),
            VaultDeliverItem("OPENAI_API_KEY", "also-not-real", VaultTarget.computer(), "env"),
        )
        assertEquals(example("deliver_request"), Json.parseToJsonElement(VaultWire.encodeDeliver(VaultDeliverRequest(items))))
    }

    @Test
    fun onlyUpdatesSendThePreviousGeneration() {
        val first = VaultDeliverItem("K", "example", VaultTarget.computer(), "env")
        val update = first.copy(expectedGeneration = 4_294_967_297L)
        val request = VaultDeliverRequest(listOf(first, update))
        val encoded = VaultWire.encodeDeliver(request)
        val items = Json.parseToJsonElement(encoded).jsonObject.getValue("items").jsonArray
        assertFalse("expected_generation" in items[0].jsonObject)
        assertEquals(JsonPrimitive(update.expectedGeneration), items[1].jsonObject["expected_generation"])
        assertEquals(request, VaultWire.json.decodeFromString(VaultDeliverRequest.serializer(), encoded))
    }

    @Test
    fun supersededDeliveryIsRefused() {
        val receipt = VaultWire.decodeDeliver(
            """{"receipts":[{"name":"K","status":"refused","reason":"superseded"}]}""",
        ).receipts.single()
        assertEquals(VaultDeliverStatus.REFUSED, receipt.status)
        assertEquals(VaultRefusal.SUPERSEDED, receipt.reason)
    }

    @Test
    fun deliverResponseDecodes() {
        val receipts = VaultWire.decodeDeliver(text("deliver_response")).receipts
        assertEquals(listOf(VaultDeliverStatus.WRITTEN, VaultDeliverStatus.REFUSED, VaultDeliverStatus.WRITTEN), receipts.map { it.status })
        assertEquals(4L, receipts[0].generation)
        assertTrue(receipts[0].summary.orEmpty().startsWith("Injected STRIPE_TEST_KEY"))
        assertEquals(VaultRefusal.OUTSIDE_ROOT, receipts[1].reason)
        assertNull(receipts[1].generation)
        assertNull(receipts[0].reason)
    }

    @Test
    fun removeRequestDecodesAndEncodesToTheSameJson() {
        val body = VaultWire.json.decodeFromString(VaultRemoveRequest.serializer(), text("remove_request"))
        assertEquals(listOf(4L, 1L), body.items.map { it.generation })
        assertEquals(VaultTarget.workspace("w3"), body.items[0].target)
        assertEquals(example("remove_request"), Json.parseToJsonElement(VaultWire.encodeRemove(body)))
    }

    @Test
    fun removeAndHeldResponsesDecode() {
        val removed = VaultWire.decodeRemove(text("remove_response")).receipts
        assertEquals(listOf(VaultRemoveStatus.REMOVED, VaultRemoveStatus.SUPERSEDED), removed.map { it.status })

        val held = VaultWire.decodeHeld(text("held_response")).held
        assertEquals(listOf("STRIPE_TEST_KEY", "OPENAI_API_KEY"), held.map { it.name })
        assertEquals("/home/user/code/app", held[0].worktree)
        assertEquals(1765200200L, held[0].written)
        assertNull(held[1].worktree)
        assertEquals(VaultTarget.computer(), held[1].target)
    }

    @Test
    fun everyFixtureEnumWordIsKnown() {
        val enums = example("enums").jsonObject
        fun words(name: String) = enums.getValue(name).jsonArray.map { (it as JsonPrimitive).content }
        fun <T> decode(serializer: kotlinx.serialization.KSerializer<T>, word: String): T =
            VaultWire.json.decodeFromString(serializer, JsonPrimitive(word).toString())

        assertEquals(VaultRequestSource.entries.size - 1, words("source").size)
        for (word in words("source")) assertNotEquals(word, VaultRequestSource.UNKNOWN, decode(VaultRequestSource.serializer(), word))
        assertEquals(VaultDeliverStatus.entries.size - 1, words("deliver_status").size)
        for (word in words("deliver_status")) assertNotEquals(word, VaultDeliverStatus.UNKNOWN, decode(VaultDeliverStatus.serializer(), word))
        // Conditional updates extend the original v1 refusal vocabulary.
        val refusals = words("refusal").toSet() + "superseded"
        assertEquals(VaultRefusal.entries.toSet() - VaultRefusal.UNKNOWN, refusals.map { decode(VaultRefusal.serializer(), it) }.toSet())
        assertEquals(VaultRemoveStatus.entries.size - 1, words("remove_status").size)
        for (word in words("remove_status")) assertNotEquals(word, VaultRemoveStatus.UNKNOWN, decode(VaultRemoveStatus.serializer(), word))
        // Every destination prefix has its own wording.
        for (prefix in words("dest_prefixes")) {
            val dest = if (prefix.endsWith(":")) "${prefix}x" else prefix
            assertFalse(prefix, VaultWording.written(dest).startsWith("Written to $dest"))
        }
    }

    @Test
    fun wordsFromANewerDaemonDecodeAsUnknown() {
        val receipts = VaultWire.decodeDeliver(
            """{"receipts":[{"name":"A","status":"queued"},{"name":"B","status":"refused","reason":"on_fire"}],"extra":1}""",
        ).receipts
        assertEquals(VaultDeliverStatus.UNKNOWN, receipts[0].status)
        assertEquals(VaultDeliverStatus.REFUSED, receipts[1].status)
        assertNull(receipts[1].reason)
        val request = VaultWire.decodeRequests(
            """{"requests":[{"id":"r","pane":"p","key":"K","dest":"env","source":"radio"}]}""",
        ).requests.single()
        assertEquals(VaultRequestSource.UNKNOWN, request.source)
    }

    @Test
    fun malformedAnswersFailAsFormatErrors() {
        assertThrows(VaultFormatException::class.java) { VaultWire.decodeRequests("not json") }
        assertThrows(VaultFormatException::class.java) { VaultWire.decodeRequests("""{"requests":[{"id":"r"}]}""") }
        assertThrows(VaultFormatException::class.java) { VaultWire.decodeDeliver("""{"receipts":3}""") }
    }

    @Test
    fun aDeliveryTakesAtMostSixteenItems() {
        val item = VaultDeliverItem("A", "v", VaultTarget.computer(), "env")
        VaultWire.encodeDeliver(VaultDeliverRequest(List(VaultWire.MAX_ITEMS) { item }))
        assertThrows(IllegalArgumentException::class.java) {
            VaultWire.encodeDeliver(VaultDeliverRequest(List(VaultWire.MAX_ITEMS + 1) { item }))
        }
    }

    @Test
    fun aDeliveryNeverPrintsItsValue() {
        val item = VaultDeliverItem("A", "hunter2-not-real", VaultTarget.computer(), "env")
        assertFalse(item.toString().contains("hunter2"))
        assertFalse(VaultDeliverRequest(listOf(item)).toString().contains("hunter2"))
    }

    @Test
    fun theFixtureHoldsEveryExample() {
        val names = listOf("requests_response", "deliver_request", "deliver_response", "remove_request", "remove_response", "held_response")
        for (name in names) assertTrue(name, fixture[name] is JsonObject)
        assertTrue(example("requests_response").jsonObject["requests"] is JsonArray)
    }
}
