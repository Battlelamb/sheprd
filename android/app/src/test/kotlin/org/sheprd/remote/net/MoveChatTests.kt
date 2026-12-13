package org.sheprd.remote.net

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.SheprdJson

class MoveChatTests {
    @Test fun preservesExplicitConsentAndStopsCancellationBeforeActivation() {
        val request = MoveRequest("start", pane = "core:test", job = "test", choice = 1, clone = false)
        val wire = SheprdJson.encodeToString(MoveRequest.serializer(), request)
        assertTrue(wire.contains("\"clone\":false"))
        assertFalse(wire.contains("repository"))
        assertTrue(MoveReply("copying").canCancel)
        for (phase in listOf("cancelling", "verifying", "activating")) {
            assertTrue(MoveReply(phase).running)
            assertFalse(MoveReply(phase).canCancel)
        }
        assertFalse(MoveReply("activating").canCancel)
        assertFalse(MoveReply("uncertain").canCancel)
        assertFalse(MoveReply("done").running)
    }

    @Test fun reviewIncludesTheSelectedCheckoutAndText() {
        val response = SheprdJson.decodeFromString<MoveReply>(
            """{"phase":"review","review":{"agent":"codex","bytes":512,"total":80,
              "messages":["You · Test"],"places":[{"repository":"/test/harbor","branch":"retry","clone":true}],
              "snapshot":{"head":"aaaa","origin":"git@example.invalid:t/harbor.git","branch":"retry",
              "commits":["a"],"staged":[],"unstaged":[],"new_files":["new"]}}}""",
        )
        val review = requireNotNull(response.review)
        assertEquals(listOf("new"), review.snapshot.newFiles)
        assertEquals(80, review.total)
        assertTrue(review.places.single().clone)
    }
}
