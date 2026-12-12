import SheprdRemoteCore

/// Navigation alone cannot authorize GitHub writes. Compare the complete
/// publication with the fresh viewer and the hosted comparison.
extension GitPullHandoff {
    public func matches(_ review: HostedReview) -> Bool {
        let target = review.target
        return valid && server == target.host.name && UInt64(number) == target.number
            && baseRepository.lowercased() == "\(target.owner)/\(target.repo)".lowercased()
            && account.lowercased() == review.login.lowercased()
            && headRepository.lowercased() == review.headRepository.lowercased()
            && headRef == review.branch && baseRef == review.base
            && headOid == review.head && baseOid == review.baseOid
    }
}

extension HostedReview {
    public var revision: String { [base, baseOid, headRepository, branch, head].joined(separator: "\0") }
    public func matchesRevision(_ other: Self) -> Bool {
        sameAccountAndPull(other) && revision == other.revision
    }
}
