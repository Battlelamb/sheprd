import SheprdGitHub
import SheprdRemoteCore
import SwiftUI

/// Route on the base repository and keep the exact publication for review preflight.
struct GitPullDestination: View {
    let handoff: GitPullHandoff
    var body: some View {
        if handoff.valid, let host = GitHubHost(handoff.server) {
            let repo = handoff.baseRepository.components(separatedBy: "/")
            let route = PullRequestRoute(host: host, owner: repo[0], repo: repo[1],
                                         number: UInt64(handoff.number), url: URL(string: handoff.url))
            PullRequestDetailScreen(
                target: PullRequestTarget(host: host, owner: repo[0], repo: repo[1], number: UInt64(handoff.number)),
                summary: PullRequestSummary(publication: handoff, title: GitHubDirect.shared.title(for: route))
            )
        } else {
            ContentUnavailableView("Cannot verify pull request", systemImage: "exclamationmark.triangle")
        }
    }
}
