import Foundation
import SheprdRemoteCore
import Testing

struct HostSharingTests {
    private let epoch = UUID()
    private let id = UUID()

    private func snapshot(active: Bool) throws -> HostSharingStatus {
        let json = """
        {"epoch":"\(epoch)","session":{"id":"\(id)","label":"Demo","control":true,"active":\(active)}}
        """
        return try JSONDecoder().decode(HostSharingStatus.self, from: Data(json.utf8))
    }

    @Test func approvalsAreScopedAndCannotBeSubmittedTwice() throws {
        var review = HostSharingReview()
        let old = review.generation
        review.receive(try snapshot(active: false), generation: old)
        #expect(review.watching == nil)
        #expect(review.begin(.allow(UUID())) == nil)
        let approval = review.begin(.allow(id))
        let current = try #require(approval)
        #expect(review.pending == .allow(id))
        #expect(review.begin(.deny(id)) == nil)
        review.receive(try snapshot(active: false), generation: old)
        #expect(review.pending == .allow(id))
        review.receive(try snapshot(active: true), generation: current)
        #expect(review.watching == id)
        #expect(review.begin(.allow(id)) == nil)
        #expect(review.begin(.stop(UUID())) == nil)
        let stop = review.begin(.stop(epoch))
        let stopping = try #require(stop)
        #expect(review.watching == nil)
        review.fail("Unavailable", generation: stopping)
        #expect(review.pending == nil && review.problem == "Unavailable")
        review.receive(try snapshot(active: true), generation: stopping)
        #expect(review.watching == nil)
    }

    @Test func homeNoticeAndWireActions() throws {
        let home = try JSONDecoder().decode(Home.self, from: Data("""
        {"computer":"Studio","fingerprint":"A","connected":true,"waiting":0,"workspaces":[],"host_request":"\(id)"}
        """.utf8))
        #expect(home.hostRequest == id)
        for (action, op, key, value) in [(HostSharingAction.allow(id),"allow","id",id),
                                          (.deny(id),"deny","id",id), (.stop(epoch),"stop","epoch",epoch)] {
            let body = try JSONEncoder().encode(action)
            let request = try JSONDecoder().decode([String: String].self, from: body)
            #expect(request == ["op": op, key: value.uuidString])
        }
    }
}
