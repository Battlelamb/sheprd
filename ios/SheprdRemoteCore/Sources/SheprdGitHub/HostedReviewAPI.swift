import Foundation

extension HostedReview {
    /// Build only known operations. User input never becomes part of a GraphQL document.
    func request(_ action: Action, token: GitHubToken) throws -> URLRequest {
        let path = "/repos/\(GitHubAPI.segment(target.owner))/\(GitHubAPI.segment(target.repo))"
        let pull = "\(path)/pulls/\(target.number)"
        func json(_ url: URL, _ method: String, _ payload: [String: Any]) throws -> URLRequest {
            var req = GitHubHTTP.request(url, token: token, method: method)
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            let data = try JSONSerialization.data(withJSONObject: payload)
            guard data.count <= 512 * 1024 else { throw GitHubError.tooLarge }
            req.httpBody = data
            return req
        }
        func rest(_ route: String, _ method: String, _ body: [String: Any]) throws -> URLRequest {
            guard let url = URL(string: target.host.restBase.absoluteString + route) else { throw GitHubError.malformed }
            return try json(url, method, body)
        }
        func graph(_ field: String, _ values: [String: String], _ result: String) throws -> URLRequest {
            let input = field.prefix(1).uppercased() + field.dropFirst() + "Input!"
            let query = "mutation($input:\(input)){ result:\(field)(input:$input){ value:\(result){ id } } }"
            return try json(target.host.graphQL, "POST", ["query": query, "variables": ["input": values]])
        }
        switch action {
        case let .review(verdict, text, comments):
            let notes = try JSONSerialization.jsonObject(with: JSONEncoder().encode(comments))
            return try rest(pull + "/reviews", "POST", [
                "commit_id": head, "event": verdict.rawValue, "body": text, "comments": notes,
            ])
        case let .reply(thread, text):
            return try graph("addPullRequestReviewThreadReply", ["pullRequestReviewThreadId": thread, "body": text], "comment")
        case let .resolve(thread, value):
            return try graph(value ? "resolveReviewThread" : "unresolveReviewThread", ["threadId": thread], "thread")
        case let .viewed(file, value):
            return try graph(value ? "markFileAsViewed" : "unmarkFileAsViewed", ["pullRequestId": id, "path": file], "pullRequest")
        case let .setDraft(value):
            return try graph(value ? "convertPullRequestToDraft" : "markPullRequestReadyForReview", ["pullRequestId": id], "pullRequest")
        case let .reviewer(name, remove):
            let team = name.hasPrefix("/")
            return try rest(pull + "/requested_reviewers", remove ? "DELETE" : "POST",
                            [team ? "team_reviewers" : "reviewers": [team ? String(name.dropFirst()) : name]])
        case let .close(close):
            return try rest(pull, "PATCH", ["state": close ? "closed" : "open"])
        case let .edit(title, body):
            return try rest(pull, "PATCH", ["title": title, "body": body])
        case let .rerun(run):
            return try rest("\(path)/actions/runs/\(run)/rerun-failed-jobs", "POST", [:])
        }
    }
}

extension GitHubAPI {
    func hostedReview(_ target: PullRequestTarget, token: GitHubToken) async throws -> HostedReview {
        var req = GitHubHTTP.request(target.host.graphQL, token: token, method: "POST")
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let variables: [String: Any] = ["owner": target.owner, "repo": target.repo, "number": target.number]
        req.httpBody = try JSONSerialization.data(withJSONObject: ["query": HostedReview.query, "variables": variables])
        let response = try await send(req, host: target.host, limit: .whole(max: Self.graphQLLimit))
        guard response.status == 200 else { throw GitHubHTTP.failure(response, now: now()) }
        return try HostedReview(data: response.body, target: target)
    }

    func perform(_ action: HostedReview.Action, confirmed: HostedReview, token: GitHubToken) async throws -> ReviewOutcome {
        let current = try await hostedReview(confirmed.target, token: token)
        guard current.permits(action, confirmed: confirmed) else { return .changed }
        let request = try current.request(action, token: token)
        try Task.checkCancellation()
        // Once dispatched, never fall through to credential retry or replay.
        do {
            let response = try await send(request, host: current.target.host, limit: .whole(max: Self.graphQLLimit))
            if (400..<500).contains(response.status) { return .refused }
            guard (200..<300).contains(response.status) else { return .uncertain }
            if request.url == current.target.host.graphQL {
                let root = try JSONSerialization.jsonObject(with: response.body) as? [String: Any]
                let result = (root?["data"] as? [String: Any])?["result"] as? [String: Any]
                guard root?["errors"] == nil, (result?["value"] as? [String: Any])?["id"] is String else { return .uncertain }
            }
            return .accepted
        } catch { return .uncertain }
    }
}

public enum ReviewOutcome: Sendable {
    case accepted, changed, refused, uncertain, unavailable

    public var message: String {
        switch self {
        case .accepted: "GitHub accepted the change."
        case .changed: "The account, revision or permissions changed. Refresh and review again."
        case .refused: "GitHub refused the change. Check permissions, branch rules and rate limits."
        case .uncertain: "Response lost. Check GitHub before trying again. Nothing will be retried automatically."
        case .unavailable: "Could not verify this revision or account. Reconnect and refresh."
        }
    }
}

extension PullRequestReader {
    public func review(_ target: PullRequestTarget, login: String, source: Lenders) async -> (review: HostedReview, phone: Bool)? {
        guard !login.isEmpty else { return nil }
        return await attemptWithOrigin(host: target.host, source: source) { api, token, viewer, phone in
            guard viewer.lowercased() == login.lowercased() else { throw GitHubError.forbidden }
            let result = try await api.hostedReview(target, token: token)
            guard result.login.lowercased() == login.lowercased() else { throw GitHubError.forbidden }
            return (result, phone)
        }
    }

    public func submit(_ action: HostedReview.Action, confirmed: HostedReview, source: Lenders) async -> ReviewOutcome {
        let result = await mutate(host: confirmed.target.host, asLogin: confirmed.login, source: source) { api, token in
            try await api.perform(action, confirmed: confirmed, token: token)
        }
        return (try? result.get()) ?? .unavailable
    }

    public func reviewLog(_ job: UInt64, for review: HostedReview, source: Lenders) async -> String? {
        let target = review.target
        guard review.checks.contains(where: { $0.job == job && $0.failed }) else { return nil }
        let result = await mutate(host: target.host, asLogin: review.login, source: source) { api, token in
            try await api.jobLog(host: target.host, owner: target.owner, repo: target.repo, job: job, token: token)
        }
        return try? result.get()
    }
}
