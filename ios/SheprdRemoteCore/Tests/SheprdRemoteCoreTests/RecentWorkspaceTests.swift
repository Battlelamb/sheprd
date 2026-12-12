import Foundation
import SheprdRemoteCore
import Testing

@Suite struct RecentWorkspaceTests {
    private func made(_ device: String, _ folder: String = "/Users/me/code/api", at ms: UInt64 = 1) -> RecentWorkspace.Made {
        .init(device: device, workspace: RecentWorkspace(
            folder: folder, project: URL(filePath: folder).lastPathComponent,
            start: "new_branch", opens: "shell", agent: "codex", updatedMs: ms
        ))
    }

    private func options(_ folders: [String]) throws -> NewOptions {
        let body: [String: Any] = ["agents": [Any](), "recent": folders, "roots": [Any]()]
        return try JSONDecoder().decode(NewOptions.self, from: JSONSerialization.data(withJSONObject: body))
    }

    private func home(_ recent: RecentWorkspace?) -> Home {
        var home = Home(computer: "c", fingerprint: "f", connected: true, waiting: 0, workspaces: [])
        home.recentWorkspace = recent
        return home
    }

    @Test func theSameComputerOffersTheSameFolder() throws {
        let options = try options(["/Users/me/other/api", "/Users/me/code/api"])
        #expect(made("mac").folder(on: "mac", options: options, home: nil) == "/Users/me/code/api")
    }

    @Test func anotherComputerOffersItsOwnCopyOfTheProject() throws {
        let options = try options(["/home/me/web", "/home/me/api"])
        #expect(made("mac").folder(on: "linux", options: options, home: nil) == "/home/me/api")
    }

    @Test func aFolderNoLongerOfferedIsNotChosen() throws {
        #expect(made("mac").folder(on: "mac", options: try options(["/Users/me/code/web"]), home: nil) == nil)
    }

    @Test func theLatestWorkspaceOfAnyPhoneWins() {
        let homes = [
            (device: "mac", home: Optional(home(made("mac", "/code/api", at: 10).workspace))),
            (device: "linux", home: Optional(home(made("linux", "/code/web", at: 20).workspace))),
            (device: "old", home: Optional(home(nil))),
            (device: "offline", home: nil),
        ]
        #expect(RecentWorkspace.latest(local: nil, homes: homes) == made("linux", "/code/web", at: 20))
        #expect(RecentWorkspace.latest(local: made("old", at: 15), homes: homes)?.device == "linux")
        #expect(RecentWorkspace.latest(local: made("old", at: 30), homes: homes)?.device == "old")
        #expect(RecentWorkspace.latest(local: nil, homes: []) == nil)
    }

    @Test func itSurvivesBeingSaved() throws {
        var choice = made("mac")
        choice.workspace.backend = "tmux"
        choice.workspace.terminal = "codex"
        let saved = try JSONEncoder().encode(choice)
        #expect(try JSONDecoder().decode(RecentWorkspace.Made.self, from: saved) == choice)
    }
}
