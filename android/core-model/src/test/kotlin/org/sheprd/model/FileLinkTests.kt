package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class FileLinkTests {
    @Test
    fun parsesFileUrlsWithLineRangesAndPercentEncoding() {
        assertEquals(
            FileLink(
                path = "/Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs",
                absolute = true,
                startLine = 234,
                endLine = 305,
            ),
            FileLink.parse("file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs#L234-L305"),
        )
        assertEquals(
            FileLink(path = "/Users/penso/My Docs/notes.md", absolute = true, startLine = 12, endLine = null),
            FileLink.parse("file://localhost/Users/penso/My%20Docs/notes.md#L12"),
        )
        assertEquals(
            FileLink(path = "C:/Users/penso/repo/src/main.rs", absolute = true, startLine = 10, endLine = 20),
            FileLink.parse("file:///C:/Users/penso/repo/src/main.rs#L10-L20"),
        )
        assertEquals(
            FileLink(path = "/tmp/docs/guide.md", absolute = true, startLine = null, endLine = null),
            FileLink.parse("file:///tmp/docs/guide.md#ui-feedback"),
        )
    }

    @Test
    fun parsesRelativeAndColonLinePaths() {
        assertEquals(
            FileLink(path = "crates/sheprd-gpui/src/chat/view.rs", absolute = false, startLine = 555, endLine = 565),
            FileLink.parse("crates/sheprd-gpui/src/chat/view.rs#L555-L565"),
        )
        assertEquals(
            FileLink(path = "docs/notes.md", absolute = false, startLine = 12, endLine = null),
            FileLink.parse("./docs/notes.md:12:4"),
        )
        assertEquals(
            FileLink(path = "/repo/src/lib.rs", absolute = true, startLine = 7, endLine = 15),
            FileLink.parse("/repo/src/lib.rs:7-15"),
        )
        assertEquals(
            FileLink(path = "docs/My Notes.md", absolute = false, startLine = null, endLine = null),
            FileLink.parse("docs/My%20Notes.md"),
        )
        assertEquals(
            FileLink(path = "/repo/My Notes.md", absolute = true, startLine = 10, endLine = null),
            FileLink.parse("/repo/My%20Notes.md:10"),
        )
        assertEquals(
            FileLink(path = "docs/😀100%.md", absolute = false, startLine = null, endLine = null),
            FileLink.parse("docs/😀100%.md"),
        )
        assertEquals(
            FileLink(path = "/repo/😀 My Notes.md", absolute = true, startLine = 3, endLine = null),
            FileLink.parse("file:///repo/😀%20My%20Notes.md#L3"),
        )
    }

    @Test
    fun rejectsUnsafeSchemesRemoteFileHostsAndTraversal() {
        val rejected = listOf(
            "",
            "#section",
            "?query=1",
            "https://example.com/a.rs",
            "http://example.com/a.rs",
            "javascript:alert(1)",
            "data:text/plain,hi",
            "mailto:user@example.com",
            "tel:123",
            "sms:456",
            "javascript:1",
            "intent://x#Intent;end",
            "sheprd://chat/p1",
            "sheprd://file/0123abcd-0123-4567-89ab-0123456789ab-a.txt",
            "file://other-host/share/secret.rs",
            "//other-host/share/secret.rs",
            "\\\\other-host\\share\\secret.rs",
            "C:relative\\notes.md",
            "../outside.rs",
            "docs/%2e%2e/secret.md",
            "docs/bad%00name.md",
            "docs/bad%0aname.md",
            "docs/bad%FFname.md",
            "file:///tmp/bad%00name.rs",
            "/tmp/bad\nname.rs",
            "file:///tmp/" + "x".repeat(4096),
        )
        for (raw in rejected) {
            assertNull("Expected null for $raw", FileLink.parse(raw))
        }
    }

    @Test
    fun resolvesAgainstCurrentAndLongestMatchingWorkspace() {
        val worktree = Home.Workspace(
            id = "w-current",
            label = "misty-quartz",
            branch = "misty-quartz",
            cwd = "/Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2",
        )
        val other = Home.Workspace(
            id = "w-other",
            label = "other",
            branch = "main",
            cwd = "/Users/penso/code/other",
        )
        val link = FileLink.parse(
            "file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs#L234-L305",
        )!!
        val resolved = FileLink.resolve(link, worktree, listOf(worktree, other))!!
        assertEquals("w-current", resolved.workspace.id)
        assertEquals("crates/sheprd-gpui/src/chat/view/home.rs", resolved.relativePath)
        assertEquals(234, resolved.startLine)
        assertEquals(305, resolved.endLine)

        val otherLink = FileLink.parse("file:///Users/penso/code/other/README.md#L5")!!
        val resolvedOther = FileLink.resolve(otherLink, worktree, listOf(worktree, other))!!
        assertEquals("w-other", resolvedOther.workspace.id)
        assertEquals("README.md", resolvedOther.relativePath)
        assertEquals(5, resolvedOther.startLine)

        // Subdirectory workspace defers to probe root when sharing a parent directory
        val subdir = Home.Workspace(id = "w-sub", label = "sub", branch = "main", cwd = "/Users/penso/repo/crates/app")
        val siblingLink = FileLink.parse("file:///Users/penso/repo/docs/guide.md")!!
        val resolvedSub = FileLink.resolve(siblingLink, subdir, listOf(subdir))!!
        assertEquals("w-sub", resolvedSub.workspace.id)
        assertNull(resolvedSub.relativePath)
        assertEquals("/Users/penso/repo/docs/guide.md", resolvedSub.absolutePath)
        assertEquals("docs/guide.md", FileLink.relativeToRoot(resolvedSub.absolutePath!!, "/Users/penso/repo"))

        // Subdirectory workspace directly under `/` still reaches probe for sibling files
        val rootRepoSubdir = Home.Workspace(id = "w-root-sub", label = "app", branch = "main", cwd = "/repo/crates/app")
        val rootSibling = FileLink.parse("file:///repo/docs/guide.md")!!
        val resolvedRootSub = FileLink.resolve(rootSibling, rootRepoSubdir, listOf(rootRepoSubdir))!!
        assertEquals("w-root-sub", resolvedRootSub.workspace.id)
        assertNull(resolvedRootSub.relativePath)
        assertEquals("docs/guide.md", FileLink.resolveProbed(resolvedRootSub.absolutePath, null, rootRepoSubdir.cwd, "/repo", "/repo/crates/app"))

        // Unrelated system path is refused immediately
        assertNull(FileLink.resolve(FileLink.parse("file:///etc/hosts")!!, worktree, listOf(worktree, other)))
    }

    @Test
    fun resolvesProbedPathsAcrossSymlinksAndSubdirectoryWorkspaces() {
        // Symlinked workspace root: `/home/me/project` -> `/mnt/project`
        assertEquals(
            "src/main.rs",
            FileLink.resolveProbed(
                absolutePath = "/home/me/project/src/main.rs",
                relativePath = "src/main.rs",
                workspaceCwd = "/home/me/project",
                probedRoot = "/mnt/project",
                probedCwd = "/mnt/project",
            ),
        )
        // Symlinked subdirectory workspace: `/home/me/project/app` -> `/mnt/project/app`
        assertEquals(
            "app/src/main.rs",
            FileLink.resolveProbed(
                absolutePath = "/home/me/project/app/src/main.rs",
                relativePath = "src/main.rs",
                workspaceCwd = "/home/me/project/app",
                probedRoot = "/mnt/project",
                probedCwd = "/mnt/project/app",
            ),
        )
        // Relative link from subdirectory workspace rebases onto probed root
        assertEquals(
            "app/src/main.rs",
            FileLink.resolveProbed(
                absolutePath = null,
                relativePath = "src/main.rs",
                workspaceCwd = "/home/me/project/app",
                probedRoot = "/mnt/project",
                probedCwd = "/mnt/project/app",
            ),
        )
        // Out-of-checkout absolute path is refused
        assertNull(
            FileLink.resolveProbed(
                absolutePath = "/etc/hosts",
                relativePath = null,
                workspaceCwd = "/home/me/project",
                probedRoot = "/mnt/project",
                probedCwd = "/mnt/project",
            ),
        )
    }

    @Test
    fun handlesMacOsPrivateAliasAndSubdirectoryCwdRebase() {
        assertEquals(
            "src/main.rs",
            FileLink.relativeToRoot("/var/folders/tmp/repo/src/main.rs", "/private/var/folders/tmp/repo"),
        )
        assertEquals(
            "crates/app/src/main.rs",
            FileLink.relativeFromCwd("src/main.rs", "/Users/penso/repo/crates/app", "/Users/penso/repo"),
        )
    }
}
