package org.sheprd.model

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class MobileGitTests {
    @Test fun partialIndexAndFork() {
        val sample = File("../../ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/v2/mobile_git.json").readText()
        val answer = SheprdJson.decodeFromString<GitReply>(sample)
        val status = requireNotNull(answer.status)
        assertEquals(1, status.staged.size)
        assertEquals(1, status.unstaged.size)
        assertEquals(GitAction.stage, status.reviewAction("clock", false, "first")?.action)
        assertEquals(GitAction.unstage, status.reviewAction("clock", true, "first")?.action)
        assertNull(status.reviewAction("clock", true, "old"))
        assertTrue(status.canPush)
        assertFalse(status.canAdvance)
        val pull = requireNotNull(answer.pull)
        assertTrue(pull.valid)
        assertFalse(pull.copy(number = 43).valid)
        assertNotEquals(pull.baseRepository, pull.headRepository)
        assertEquals(status.tip, pull.headOid)
        assertFalse(GitAction.receipt.writes)
        val req = GitRequest(GitAction.create, draft = true)
        assertTrue(SheprdJson.encodeToString(GitRequest.serializer(), req).contains("\"draft\":true"))
        assertNotEquals(req.id, GitRequest(GitAction.create).id)
    }
}
