import Testing
@testable import SheprdRemoteCore

/// What a chat says about the link to its computer.
struct ChatLinkNoticeTests {
    @Test func aLiveOrOutdatedComputerShowsNothing() {
        #expect(ChatLinkNotice(.online(origin: "lan"), computer: "Studio", patient: true) == nil)
        #expect(ChatLinkNotice(.outdated, computer: "Studio", patient: true) == nil)
        #expect(ChatLinkNotice(nil, computer: "Studio", patient: true) == nil)
    }

    @Test func connectingWaitsOutTheGracePeriod() {
        #expect(ChatLinkNotice(.connecting, computer: "Studio", patient: false) == nil)
        #expect(ChatLinkNotice(.connecting, computer: "Studio", patient: true)?.kind == .connecting)
    }

    @Test func offlineNamesTheComputerAndKeepsItsReason() {
        let notice = ChatLinkNotice(.offline(reason: "Connection refused"), computer: "Studio", patient: false)
        #expect(notice?.title == "Can't reach Studio")
        #expect(notice?.detail == "Connection refused")
        let plain = ChatLinkNotice(.offline(reason: " "), computer: "Studio", patient: false)
        #expect(plain?.detail == "Chat messages can wait on this phone. Retrying…")
    }

    @Test func anUnpairedComputerSaysSo() {
        #expect(ChatLinkNotice(.revoked, computer: "Studio", patient: false)?.kind == .unpaired)
    }
}
