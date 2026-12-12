import Foundation
import Testing
@testable import SheprdRemoteCore

/// Which entries a pending request is offered, which request a card
/// stands for, and the answer's steps.
struct VaultMatchTests {
    static let device = "dev-studio"

    static func request(repository: String? = "https://github.com/org/app") -> VaultRequest {
        VaultRequest(
            id: "rq-1", pane: "p-12", workspace: "w3", computer: "Studio", worktree: "/home/user/code/app",
            repository: repository, key: "STRIPE_TEST_KEY", dest: "env-file:.env.test.local", created: 10
        )
    }

    static func entry(_ name: String = "STRIPE_TEST_KEY", scope: VaultScope) -> VaultEntry {
        VaultEntry(id: VaultEntry.newID(), name: name, scope: scope, created: 0, updated: 0, sealed: "")
    }

    @Test func matchesOnNameAndAnyComputer() {
        let entry = Self.entry(scope: VaultScope(anyComputer: true))
        #expect(VaultMatch.matches(entry, for: Self.request(), device: Self.device))
    }

    @Test func matchesOnThisComputersDeviceID() {
        let entry = Self.entry(scope: VaultScope(computers: ["other", Self.device]))
        #expect(VaultMatch.matches(entry, for: Self.request(), device: Self.device))
        #expect(VaultMatch.misses(entry, for: Self.request(), device: "elsewhere") == [.computer])
    }

    @Test func anEmptyScopeIsNeverOffered() {
        let entry = Self.entry(scope: VaultScope())
        #expect(VaultMatch.misses(entry, for: Self.request(), device: Self.device) == [.computer])
    }

    @Test func anotherNameIsNotOffered() {
        let entry = Self.entry("STRIPE_LIVE_KEY", scope: VaultScope(anyComputer: true))
        #expect(VaultMatch.misses(entry, for: Self.request(), device: Self.device) == [.name])
    }

    @Test func listedRepositoriesMustIncludeTheRequests() {
        let scoped = VaultScope(anyComputer: true, repositories: ["  https://github.com/org/app "])
        #expect(VaultMatch.matches(Self.entry(scope: scoped), for: Self.request(), device: Self.device))
        let other = VaultScope(anyComputer: true, repositories: ["https://github.com/org/infra"])
        #expect(VaultMatch.misses(Self.entry(scope: other), for: Self.request(), device: Self.device) == [.repository])
        // A request outside any repository does not match a scoped entry.
        #expect(VaultMatch.misses(Self.entry(scope: scoped), for: Self.request(repository: nil), device: Self.device) == [.repository])
        // A prefix or a case change is another repository.
        let prefix = VaultScope(anyComputer: true, repositories: ["https://github.com/org/ap"])
        #expect(!VaultMatch.matches(Self.entry(scope: prefix), for: Self.request(), device: Self.device))
    }

    @Test func listsEveryMiss() {
        let entry = Self.entry("OTHER", scope: VaultScope(repositories: ["https://github.com/org/infra"]))
        #expect(VaultMatch.misses(entry, for: Self.request(), device: Self.device) == [.name, .computer, .repository])
    }

    @Test func findsTheOfferedEntry() {
        let wrong = Self.entry("OTHER", scope: VaultScope(anyComputer: true))
        let right = Self.entry(scope: VaultScope(computers: [Self.device]))
        #expect(VaultMatch.entry(in: [wrong, right], for: Self.request(), device: Self.device) == right)
        #expect(VaultMatch.entry(in: [wrong], for: Self.request(), device: Self.device) == nil)
    }

    @Test func findsTheCardsRequestByPaneKeyAndDestination() {
        var older = Self.request()
        older.id = "rq-0"
        older.created = 5
        var otherPane = Self.request()
        otherPane.pane = "p-3"
        var otherDest = Self.request()
        otherDest.dest = "env"
        let requests = [older, Self.request(), otherPane, otherDest]
        let found = VaultRequest.pending(in: requests, pane: "p-12", key: "STRIPE_TEST_KEY", dest: " env-file:.env.test.local ")
        #expect(found?.id == "rq-1")
        #expect(VaultRequest.pending(in: requests, pane: "p-12", key: "STRIPE_TEST_KEY", dest: "file:x") == nil)
        #expect(VaultRequest.pending(in: requests, pane: "p-9", key: "STRIPE_TEST_KEY", dest: "env") == nil)
        // A card without a destination matches on pane and key.
        #expect(VaultRequest.pending(in: [older], pane: "p-12", key: "STRIPE_TEST_KEY", dest: "")?.id == "rq-0")
    }

    @Test func aCommandsRequestAnswersOnlyItsOwnCard() {
        let asked = { (id: String, source: VaultRequestSource) in
            VaultRequest(id: id, pane: "p-1", computer: "Studio", key: "API_KEY", dest: "env", title: "", reason: "", source: source)
        }
        let requests = [asked("rq-1", .chat), asked("cmd-1", .command)]
        let find = { (requests: [VaultRequest], id: String?) in
            VaultRequest.pending(in: requests, pane: "p-1", key: "API_KEY", dest: "env", id: id)?.id
        }
        #expect(find(requests, "cmd-1") == "cmd-1")
        #expect(find(requests, nil) == "rq-1")
        #expect(find([requests[1]], nil) == nil)
        #expect(find([requests[0]], "cmd-1") == nil)
    }

    @Test func anAnswerIsPendingFromTheTap() {
        var answer = VaultAnswer()
        let started1 = answer.start(unlocking: "STRIPE_TEST_KEY", computer: "Studio")
        #expect(started1)
        #expect(answer.step == .unlocking(name: "STRIPE_TEST_KEY"))
        #expect(answer.pending)
        // A second tap while pending sends nothing.
        let started2 = answer.start(unlocking: nil, computer: "Studio")
        #expect(!started2)
        answer.send(to: "Studio")
        #expect(answer.step == .sending(computer: "Studio"))
        answer.finish(VaultDeliverReceipt(name: "STRIPE_TEST_KEY", status: .written, generation: 1), dest: "env-file:.env.local")
        #expect(answer.step == .written(dest: "env-file:.env.local"))
        #expect(!answer.pending)
        let started3 = answer.start(unlocking: nil, computer: "Studio")
        #expect(!started3)
    }

    @Test func aFailureEndsThePendingStep() {
        var answer = VaultAnswer()
        let started4 = answer.start(unlocking: nil, computer: "Studio")
        #expect(started4)
        answer.fail("Studio is not connected.")
        #expect(answer.step == .failed("Studio is not connected."))
        #expect(!answer.pending)
        let started5 = answer.start(unlocking: nil, computer: "Studio")
        #expect(started5)
        answer.finish(nil, dest: "env")
        #expect(!answer.pending)
        let started6 = answer.start(unlocking: "K", computer: "Studio")
        #expect(started6)
        answer.cancel()
        #expect(answer.step == .idle)
    }

    @Test func aRefusalKeepsItsReason() {
        var answer = VaultAnswer()
        _ = answer.start(unlocking: nil, computer: "Studio")
        answer.finish(VaultDeliverReceipt(name: "K", status: .refused, reason: .notIgnored), dest: "env-file:.env.local")
        #expect(answer.step == .refused(.notIgnored, dest: "env-file:.env.local"))
        let started7 = answer.start(unlocking: nil, computer: "Studio")
        #expect(started7)
    }

    @Test func namesDestinations() {
        #expect(VaultDestination.written("env-file:.env.local") == "Written to .env.local")
        #expect(VaultDestination.written("file:.secrets/deploy_key") == "Written to .secrets/deploy_key")
        #expect(VaultDestination.place("keychain:stripe") == "the keychain item stripe")
        #expect(VaultDestination.written("env") == "Saved for agents started on this computer")
        #expect(VaultRefusal.notIgnored.words(dest: "env-file:.env.local").contains(".env.local"))
    }
}
