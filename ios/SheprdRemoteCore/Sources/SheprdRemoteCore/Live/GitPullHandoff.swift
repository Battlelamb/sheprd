import Foundation

public struct GitPullHandoff: Decodable, Sendable, Hashable, Identifiable {
    public let provider, server, baseRepository, headRepository, url, baseRef, headRef: String
    public let baseOid, headOid, workingBranch, account: String
    public let number: Int
    public var id: String { url }

    public var valid: Bool {
        let slug = #"^[a-zA-Z0-9_-][a-zA-Z0-9_.-]*/[a-zA-Z0-9_-][a-zA-Z0-9_.-]*$"#
        return provider == "github" && server == "github.com" && number > 0
            && [baseRepository, headRepository].allSatisfy { $0.range(of: slug, options: .regularExpression) != nil }
            && [baseOid, headOid].allSatisfy { $0.count == 40 && $0.allSatisfy(\.isHexDigit) }
            && [baseRef, headRef, workingBranch, account].allSatisfy { !$0.isEmpty }
            && url == "https://\(server)/\(baseRepository)/pull/\(number)"
    }
}
