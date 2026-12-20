import Foundation
import Testing
@testable import SheprdRemoteCore

/// The account sheet and the avatar's dot, as Android's
/// `AccountModelsTests` checks them.
struct AccountStatusTests {
    private let online = LinkStatus.online(origin: "http://studio.local:7714")

    @Test func theDotShowsAComputerThatNeedsALookOverOneConnecting() {
        #expect(AccountLink([]) == nil)
        #expect(AccountLink([.init(status: online)]) == .connected)
        #expect(AccountLink([.init(status: online), .init(status: .connecting)]) == .connecting)
        for trouble: LinkStatus in [.revoked, .outdated] {
            #expect(AccountLink([.init(status: .connecting), .init(status: trouble)]) == .attention)
        }
        #expect(AccountLink([.init(status: online, needsUpdate: true)]) == .attention)
    }

    @Test func aComputerMerelyOfflineNeedsNoLook() {
        let offline = AccountLink.Entry(status: .offline(reason: "timed out"))
        #expect(AccountLink([.init(status: online), offline, offline]) == .connected)
        #expect(AccountLink([.init(status: .connecting), offline]) == .connecting)
        #expect(AccountLink([offline, offline]) == .offline)
        #expect(AccountLink([offline, .init(status: .revoked)]) == .attention)
    }

    @Test func theDotIsSpokenNotOnlyColored() {
        #expect(AccountLink.attention.label == "A computer needs a look")
        #expect(AccountLink.connecting.label == "Connecting to a computer")
        #expect(AccountLink.connected.label == "All computers connected")
        #expect(AccountLink.offline.label == "Every computer offline")
    }

    @Test func theSheetSaysWhatTheExclamationMarkIsAbout() {
        #expect(AccountSummary.troubleLine([.init(status: online), .init(status: .connecting)]) == nil)
        let offline = AccountLink.Entry(status: .offline(reason: "timed out"))
        #expect(AccountSummary.troubleLine([offline, offline, .init(status: online)]) == nil)
        #expect(AccountSummary.troubleLine([offline, .init(status: online, needsUpdate: true)]) == "1 needs an update")
        #expect(AccountSummary.troubleLine([.init(status: .outdated), .init(status: online, needsUpdate: true)]) == "2 need an update")
        #expect(AccountSummary.troubleLine([.init(status: .revoked), offline, .init(status: .outdated)]) == "1 unpaired · 1 needs an update")
    }

    @Test func anUnreachableComputerSaysWhyInsteadOfCountingAgents() {
        let home = Home(computer: "studio", fingerprint: "", connected: true, waiting: 1,
                        load: Home.Load(cpu: 38, memory: 50), working: 2, workspaces: [])
        #expect(AccountSummary.computerLine(status: .offline(reason: ""), needsUpdate: false, home: home) == "Offline")
        #expect(AccountSummary.computerLine(status: .revoked, needsUpdate: false, home: home) == "Unpaired")
        #expect(AccountSummary.computerLine(status: online, needsUpdate: true, home: home) == "Needs an update")
        #expect(AccountSummary.computerLine(status: online, needsUpdate: false, home: home) == "1 waiting · 38% CPU")
        var working = home
        working.waiting = 0
        #expect(AccountSummary.computerLine(status: online, needsUpdate: false, home: working) == "2 working · 38% CPU")
        #expect(AccountSummary.computerLine(status: online, needsUpdate: false, home: nil) == "Idle")
    }

    @Test func workspaceComputersShowCurrentCPUAndRunningAgentsEvenWhenOthersAreWaiting() {
        var home = Home(api: 1, computer: "studio", fingerprint: "", connected: true, waiting: 4,
                        load: Home.Load(cpu: 38, memory: 50), working: 2, workspaces: [])
        func reading() -> AccountSummary.WorkspaceComputer {
            AccountSummary.WorkspaceComputer(status: online, stale: false, home: home)
        }
        #expect(reading() == .online(load: home.load, working: 2))
        home.load?.cpu = 0
        home.working = 0
        #expect(reading() == .online(load: home.load, working: 0))
        home.connected = false
        #expect(reading() == .online(load: home.load, working: nil))
        home.connected = true
        home.load = nil
        home.working = 1
        #expect(reading() == .online(load: nil, working: 1))
        home.api = nil
        #expect(reading() == .unavailable("Needs an update"))
    }

    @Test func workspaceComputersNeverPresentCachedActivityAsLive() {
        let home = Home(api: 1, computer: "studio", fingerprint: "", connected: true, waiting: 0,
                        load: Home.Load(cpu: 38, memory: 50), working: 2, workspaces: [])
        #expect(AccountSummary.WorkspaceComputer(status: online, stale: true, home: home) == .unavailable("Updating…"))
        #expect(AccountSummary.WorkspaceComputer(status: online, stale: false, home: nil) == .unavailable("Updating…"))
        #expect(AccountSummary.WorkspaceComputer(status: .connecting, stale: false, home: home) == .unavailable("Connecting"))
        #expect(AccountSummary.WorkspaceComputer(status: .offline(reason: ""), stale: false, home: home) == .unavailable("Offline"))
    }

    @Test func usageListsEveryAccountWithALimitTightestFirstOneOnTwoComputersOnce() {
        func reading(_ id: String, _ used: Double) -> ProviderReading {
            ProviderReading(id: id, name: id, email: "\(id)@example.org",
                            windows: [UsageWindow(kind: .weekly, label: "Weekly", usedPercent: used)])
        }
        let first = ProviderUsage(providers: [reading("codex", 20), reading("claude", 80), ProviderReading(id: "openrouter", name: "OpenRouter")])
        let second = ProviderUsage(providers: [reading("claude", 80), reading("gemini", 50)])
        let now = Date(timeIntervalSince1970: 0)
        #expect(AccountSummary.tightest([first, second], at: now).map(\.reading.id) == ["claude", "gemini", "codex"])
    }

    @Test func twoAccountsOfOneProviderKeepTheirOwnRows() {
        func reading(_ email: String, _ used: Double) -> ProviderReading {
            ProviderReading(id: "claude", name: "Claude", email: email,
                            windows: [UsageWindow(kind: .weekly, label: "Weekly", usedPercent: used)])
        }
        let limits = AccountSummary.tightest([ProviderUsage(providers: [reading("a@example.org", 80)]),
                                              ProviderUsage(providers: [reading("b@example.org", 60)])],
                                             at: Date(timeIntervalSince1970: 0))
        #expect(limits.count == 2)
        #expect(Set(limits.map(\.id)).count == 2)
    }

    @Test func aPlanLimitSaysWhenItResetsIfItDoes() {
        let window = UsageWindow(kind: .weekly, label: "Weekly", usedPercent: 62, resetsAtMs: 2 * 3_600_000)
        let start = Date(timeIntervalSince1970: 0)
        #expect(AccountSummary.usageLine(window, at: start) == "62% used · resets in 2h 0m")
        #expect(AccountSummary.usageLine(UsageWindow(kind: .weekly, label: "Weekly", usedPercent: 62), at: start) == "62% used")
        #expect(AccountSummary.usageLine(window, at: start.addingTimeInterval(3 * 3600)) == "62% used")
    }
}
