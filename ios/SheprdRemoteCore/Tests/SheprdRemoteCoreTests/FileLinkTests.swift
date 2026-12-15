import Foundation
import Testing
@testable import SheprdRemoteCore

@Suite struct FileLinkTests {
    @Test func parsesFileUrlsWithLineRangesAndPercentEncoding() {
        #expect(
            FileLink.parse("file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs#L234-L305")
                == FileLink(
                    path: "/Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs",
                    absolute: true,
                    startLine: 234,
                    endLine: 305
                )
        )
        #expect(
            FileLink.parse("file://localhost/Users/penso/My%20Docs/notes.md#L12")
                == FileLink(path: "/Users/penso/My Docs/notes.md", absolute: true, startLine: 12, endLine: nil)
        )
        #expect(
            FileLink.parse("file:///C:/Users/penso/repo/src/main.rs#L10-L20")
                == FileLink(path: "C:/Users/penso/repo/src/main.rs", absolute: true, startLine: 10, endLine: 20)
        )
        #expect(
            FileLink.parse("file:///tmp/docs/guide.md#ui-feedback")
                == FileLink(path: "/tmp/docs/guide.md", absolute: true, startLine: nil, endLine: nil)
        )
    }

    @Test func parsesRelativeAndColonLinePaths() {
        #expect(
            FileLink.parse("crates/sheprd-gpui/src/chat/view.rs#L555-L565")
                == FileLink(path: "crates/sheprd-gpui/src/chat/view.rs", absolute: false, startLine: 555, endLine: 565)
        )
        #expect(
            FileLink.parse("./docs/notes.md:12:4")
                == FileLink(path: "docs/notes.md", absolute: false, startLine: 12, endLine: nil)
        )
        #expect(
            FileLink.parse("/repo/src/lib.rs:7-15")
                == FileLink(path: "/repo/src/lib.rs", absolute: true, startLine: 7, endLine: 15)
        )
        #expect(
            FileLink.parse("docs/My%20Notes.md")
                == FileLink(path: "docs/My Notes.md", absolute: false, startLine: nil, endLine: nil)
        )
        #expect(
            FileLink.parse("/repo/My%20Notes.md:10")
                == FileLink(path: "/repo/My Notes.md", absolute: true, startLine: 10, endLine: nil)
        )
        #expect(
            FileLink.parse("docs/😀100%.md")
                == FileLink(path: "docs/😀100%.md", absolute: false, startLine: nil, endLine: nil)
        )
    }

    @Test func rejectsUnsafeSchemesRemoteFileHostsAndTraversal() {
        let rejected = [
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
            "herdr-remote://chat?id=1",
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
            "file:///tmp/bad%00name.rs",
            "/tmp/bad\nname.rs",
            "file:///tmp/" + String(repeating: "x", count: 4096),
        ]
        for raw in rejected {
            #expect(FileLink.parse(raw) == nil, "Expected nil for \(raw)")
        }
    }

    @Test func resolvesAgainstCurrentAndLongestMatchingWorkspace() throws {
        let worktree = Home.Workspace(
            id: "w-current",
            label: "misty-quartz",
            branch: "misty-quartz",
            cwd: "/Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2",
            pullRequest: nil,
            chats: [],
            terminals: []
        )
        let other = Home.Workspace(
            id: "w-other",
            label: "other",
            branch: "main",
            cwd: "/Users/penso/code/other",
            pullRequest: nil,
            chats: [],
            terminals: []
        )
        let link = try #require(FileLink.parse(
            "file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs#L234-L305"
        ))
        let resolved = try #require(FileLink.resolve(link, currentWorkspace: worktree, workspaces: [worktree, other]))
        #expect(resolved.workspace.id == "w-current")
        #expect(resolved.relativePath == "crates/sheprd-gpui/src/chat/view/home.rs")
        #expect(resolved.startLine == 234)
        #expect(resolved.endLine == 305)

        let subdir = Home.Workspace(
            id: "w-sub",
            label: "sub",
            branch: "main",
            cwd: "/Users/penso/repo/crates/app",
            pullRequest: nil,
            chats: [],
            terminals: []
        )
        let sibling = try #require(FileLink.parse("file:///Users/penso/repo/docs/guide.md"))
        let resolvedSub = try #require(FileLink.resolve(sibling, currentWorkspace: subdir, workspaces: [subdir]))
        #expect(resolvedSub.workspace.id == "w-sub")
        #expect(resolvedSub.relativePath == nil)
        #expect(FileLink.relativeToRoot(resolvedSub.absolutePath ?? "", root: "/Users/penso/repo") == "docs/guide.md")

        let rootRepoSubdir = Home.Workspace(
            id: "w-root-sub",
            label: "app",
            branch: "main",
            cwd: "/repo/crates/app",
            pullRequest: nil,
            chats: [],
            terminals: []
        )
        let rootSibling = try #require(FileLink.parse("file:///repo/docs/guide.md"))
        let resolvedRootSub = try #require(FileLink.resolve(rootSibling, currentWorkspace: rootRepoSubdir, workspaces: [rootRepoSubdir]))
        #expect(resolvedRootSub.workspace.id == "w-root-sub")
        #expect(resolvedRootSub.relativePath == nil)
        #expect(
            FileLink.resolveProbed(
                absolutePath: resolvedRootSub.absolutePath,
                relativePath: nil,
                workspaceCwd: rootRepoSubdir.cwd,
                probedRoot: "/repo",
                probedCwd: "/repo/crates/app"
            ) == "docs/guide.md"
        )

        let outside = try #require(FileLink.parse("file:///etc/hosts"))
        #expect(FileLink.resolve(outside, currentWorkspace: worktree, workspaces: [worktree, other]) == nil)
    }

    @Test func resolvesProbedPathsAcrossSymlinksAndSubdirectoryWorkspaces() {
        #expect(
            FileLink.resolveProbed(
                absolutePath: "/home/me/project/src/main.rs",
                relativePath: "src/main.rs",
                workspaceCwd: "/home/me/project",
                probedRoot: "/mnt/project",
                probedCwd: "/mnt/project"
            ) == "src/main.rs"
        )
        #expect(
            FileLink.resolveProbed(
                absolutePath: "/home/me/project/app/src/main.rs",
                relativePath: "src/main.rs",
                workspaceCwd: "/home/me/project/app",
                probedRoot: "/mnt/project",
                probedCwd: "/mnt/project/app"
            ) == "app/src/main.rs"
        )
        #expect(
            FileLink.resolveProbed(
                absolutePath: nil,
                relativePath: "src/main.rs",
                workspaceCwd: "/home/me/project/app",
                probedRoot: "/mnt/project",
                probedCwd: "/mnt/project/app"
            ) == "app/src/main.rs"
        )
        #expect(
            FileLink.resolveProbed(
                absolutePath: "/etc/hosts",
                relativePath: nil,
                workspaceCwd: "/home/me/project",
                probedRoot: "/mnt/project",
                probedCwd: "/mnt/project"
            ) == nil
        )
    }

    @Test func handlesMacOsPrivateAliasAndSubdirectoryCwdRebase() {
        #expect(
            FileLink.relativeToRoot("/var/folders/tmp/repo/src/main.rs", root: "/private/var/folders/tmp/repo")
                == "src/main.rs"
        )
        #expect(
            FileLink.relativeFromCwd("src/main.rs", cwd: "/Users/penso/repo/crates/app", root: "/Users/penso/repo")
                == "crates/app/src/main.rs"
        )
    }
}
