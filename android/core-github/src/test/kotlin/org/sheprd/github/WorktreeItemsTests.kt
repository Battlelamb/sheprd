package org.sheprd.github

import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.sheprd.model.NewWorkspaceRequest
import org.sheprd.model.SheprdJson

class WorktreeItemsTests {
    @Test
    fun pullUsesTheHeadOwnerAndIssueGetsItsOwnBranch() {
        val node = SheprdJson.parseToJsonElement(
            """{"number":42,"title":"Fix login!","headRefName":"fix","headRepositoryOwner":{"login":"ana"}}""",
        ).jsonObject
        val pull = requireNotNull(worktreeItem(node, true))
        assertEquals(NewWorkspaceRequest.Source.pull(42, "fix", "ana"), pull.source)
        assertEquals("", pull.branch)
        val issue = requireNotNull(worktreeItem(node, false))
        assertEquals("42-fix-login", issue.branch)
        assertNull(issue.source)
        assertEquals("#42 Fix login!", issue.label)
    }
}
