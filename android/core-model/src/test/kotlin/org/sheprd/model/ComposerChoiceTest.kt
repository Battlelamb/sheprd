package org.sheprd.model

import org.junit.Assert.*
import org.junit.Test

class ComposerChoiceTest {
    @Test fun standaloneCommandsKeepDraftsAndAttachments() {
        val rows = ComposerChoice.choices(listOf(SlashCommand("review"), SlashCommand("compact")), emptyList(), false, false)
        assertEquals(2, rows.size)
        for (row in rows) {
            assertNull(row.applyingTo("Explain this", "Codex"))
            assertNull(row.applyingTo("/tmp", "codex"))
            assertNull(row.applyingTo("/", "Codex", hasAttachments = true))
            assertEquals(row.insertion, row.applyingTo("", "Codex"))
            assertEquals(row.insertion, row.applyingTo(row.title.take(3), "codex"))
            assertEquals(row.insertion + "Explain this", row.applyingTo("Explain this", "Claude"))
        }
    }

    @Test fun choicesRespectAgentAndDraft() {
        val rows = ComposerChoice.choices(
            listOf(SlashCommand("review"), SlashCommand("skill:pdf", "Documents"), SlashCommand("review"), SlashCommand("model")),
            listOf(TextShortcut("a", "Ship", "Commit it")), session = true, model = true,
        )
        assertEquals(listOf("/review", "pdf", "/model", "/status", "Ship"), rows.map { it.title })
        assertEquals("/review ", rows[0].applyingTo("/re", "Claude"))
        assertTrue(rows[1].matches("PDF", inline = true))
        assertTrue(rows[1].matches("skill:pd", inline = true))
        assertFalse(rows[1].matches("s", inline = true))
        assertEquals("/tmp/notes", rows[3].applyingTo("/tmp/notes", "Claude"))
        assertTrue(rows[1].matches("document", inline = false))
        assertEquals("/skill:pdf Read this", rows[1].applyingTo("Read this", "Claude"))
        assertFalse(rows[2].opensSession)
        assertEquals("Keep", rows[3].applyingTo("Keep", "Claude"))
        assertEquals("Commit it", rows[4].applyingTo("/sh", "Claude"))
        assertEquals("Keep Commit it", rows[4].applyingTo("Keep", "Claude"))
        assertEquals("", ComposerChoice.slashQuery("/"))
        assertNull(ComposerChoice.slashQuery("/review file"))
        assertNull(ComposerChoice.slashQuery("path/to"))
        assertTrue(ComposerChoice.choices(emptyList(), emptyList(), false, false).isEmpty())
    }

    @Test fun projectCommandScopeExcludesCrossProjectSkills() {
        val alphaMain = Home.Workspace(
            id = "a-main", label = "alpha", cwd = "/code/alpha",
            worktree = Home.Workspace.Worktree(key = "repo-a", label = "alpha", linked = false),
            github = Home.GitHubRepository(host = "github.com", owner = "org", name = "alpha"),
        )
        val alphaLinked = Home.Workspace(
            id = "a-wt", label = "alpha-wt", cwd = "/wt/alpha-1",
            worktree = Home.Workspace.Worktree(key = "repo-a", label = "alpha", linked = true),
        )
        val beta = Home.Workspace(
            id = "b-main", label = "beta", cwd = "/code/beta",
            worktree = Home.Workspace.Worktree(key = "repo-b", label = "beta", linked = false),
            github = Home.GitHubRepository(host = "github.com", owner = "org", name = "beta"),
        )
        val all = listOf(alphaMain, alphaLinked, beta)

        val (sameByFolder, otherByFolder) = ComposerChoice.projectWorkspaces(all, "/code/alpha/")
        assertEquals(listOf("a-main", "a-wt"), sameByFolder.map { it.id })
        assertEquals(listOf("b-main"), otherByFolder.map { it.id })

        val (sameByRepo, otherByRepo) = ComposerChoice.projectWorkspaces(
            all, "/other/path", NewSources.Repository("github.com", "org", "beta"),
        )
        assertEquals(listOf("b-main"), sameByRepo.map { it.id })
        assertEquals(listOf("a-main", "a-wt"), otherByRepo.map { it.id })

        val (sameUnknown, otherUnknown) = ComposerChoice.projectWorkspaces(all, "")
        assertTrue(sameUnknown.isEmpty())
        assertEquals(3, otherUnknown.size)

        val filtered = ComposerChoice.withoutSkills(
            listOf(SlashCommand("review"), SlashCommand("skill:project-only"), SlashCommand("compact")),
        )
        assertEquals(listOf("review", "compact"), filtered.map { it.name })
        assertEquals("agy", ComposerChoice.agentCommandKey("Antigravity"))
        assertEquals("", ComposerChoice.agentCommandKey(null))
    }
}
