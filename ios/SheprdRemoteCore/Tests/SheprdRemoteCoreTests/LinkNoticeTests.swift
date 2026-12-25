import Testing
@testable import SheprdRemoteCore

struct LinkNoticeTests {
    private let offline = LinkStatus.offline(reason: "No address answered")

    @Test func theWorstKindWinsAndNamesEveryComputerWithIt() {
        let notice = LinkNotice.worst(
            [("a", offline), ("b", .outdated), ("c", offline), ("d", .online(origin: "https://d"))],
            patient: true, dismissed: []
        )
        #expect(notice == LinkNotice(kind: .outdated, devices: ["b"]))
    }

    @Test func connectingWaitsUntilItHasLasted() {
        #expect(LinkNotice.worst([("a", .connecting)], patient: false, dismissed: []) == nil)
        #expect(LinkNotice.worst([("a", .connecting)], patient: true, dismissed: [])?.kind == .connecting)
    }

    /// Closing "2 computers are offline" keeps it closed while they stay
    /// offline; a third going offline is news.
    @Test func aClosedNoticeStaysClosedForItsComputers() throws {
        let links: [(device: String, status: LinkStatus)] = [("a", offline), ("b", offline)]
        let first = try #require(LinkNotice.worst(links, patient: true, dismissed: []))
        #expect(first.devices == ["a", "b"])
        let dismissed = first.keys
        #expect(LinkNotice.worst(links, patient: true, dismissed: dismissed) == nil)
        let third = LinkNotice.worst(links + [("c", offline)], patient: true, dismissed: dismissed)
        #expect(third == LinkNotice(kind: .offline, devices: ["c"]))
    }

    /// Closed for being offline does not hide the same computer when it
    /// turns out to be unpaired.
    @Test func aClosedKindDoesNotHideAnother() {
        let dismissed: Set<LinkNotice.Key> = [.init(device: "a", kind: .offline)]
        #expect(LinkNotice.worst([("a", .revoked)], patient: true, dismissed: dismissed)?.kind == .revoked)
    }

    @Test func aBanTakesPriorityEvenAfterDismissingOffline() throws {
        let relay = try #require(RelayEndpoint("relay.example.org"))
        let links: [(String, LinkStatus)] = [("a", .relayBanned(relay)), ("b", offline)]
        let notice = LinkNotice.worst(links, patient: true, dismissed: [.init(device: "a", kind: .offline)])
        #expect(notice == LinkNotice(kind: .relayBanned, devices: ["a"]))
    }

    @Test func aComputerBackOnlineMayNoticeAgain() {
        let dismissed: Set<LinkNotice.Key> = [.init(device: "a", kind: .offline), .init(device: "b", kind: .offline)]
        #expect(LinkNotice.cleared(dismissed, online: ["a"]) == [.init(device: "b", kind: .offline)])
    }

    @Test func agentListLeavesRoutineConnectionChangesToSettings() {
        let links: [(String, LinkStatus)] = [("a", offline), ("b", .connecting)]
        let skips = LinkNotice.agentListSkips
        #expect(LinkNotice.worst(links, patient: true, dismissed: [], skipping: skips) == nil)
        #expect(LinkNotice.worst(links, patient: true, dismissed: [])?.kind == .offline)
        let unpaired = links + [("c", LinkStatus.revoked)]
        #expect(LinkNotice.worst(unpaired, patient: true, dismissed: [], skipping: skips)?.kind == .revoked)
        let phone = skips.union([.revoked])
        #expect(LinkNotice.worst(unpaired, patient: true, dismissed: [], skipping: phone) == nil)
        #expect(LinkNotice.worst(unpaired + [("d", .outdated)], patient: true, dismissed: [], skipping: phone)?.kind == .outdated)
    }

    @Test func skippedKindsShowElsewhere() {
        let notice = LinkNotice.worst([("a", .revoked), ("b", offline)], patient: true, dismissed: [], skipping: [.revoked])
        #expect(notice == LinkNotice(kind: .offline, devices: ["b"]))
    }
}
