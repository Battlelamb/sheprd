import Foundation
import SheprdGitHub
import SheprdRemoteCore

struct ContextAnswer: Decodable, Sendable {
    let epoch: String?
    let rows: [String]?
}

extension Fleet {
    func contextAnswer(_ key: WorkspaceKey, pane: String, tab: String? = nil) async throws -> ContextAnswer {
        var fields = ["kind": tab == nil ? "chat" : "terminal", "pane": pane]
        fields["tab"] = tab
        let payload = fields
        return try await call(key.device) { client, token in
            try await client.send("POST", "/api/v2/workspaces/\(RemoteClient.segment(key.workspace))/context",
                                  body: payload, bearer: token, timeout: 15)
        }
    }

    func contextPull(_ workspace: Home.Workspace, number: UInt64) async throws -> PullRequestDetail {
        let generation = GitHubDirect.shared.signOuts
        guard number > 0, number <= Int32.max, let target = PullRequestTarget(workspace: workspace, number: number),
              let read = await GitHubReads.reader.detail(target, source: gitHubLenders),
              generation == GitHubDirect.shared.signOuts, read.detail.number == number,
              read.detail.repository.lowercased() == "\(target.owner)/\(target.repo)".lowercased(),
              read.detail.url.lowercased() == "https://\(target.host.name)/\(target.owner)/\(target.repo)/pull/\(number)".lowercased(),
              read.detail.merge?.headOid.isEmpty == false else {
            throw ContextIssue("PR unavailable. Check the repository and GitHub sign-in.")
        }
        return read.detail
    }

    func contextFile(_ item: DraftContext) async throws -> WorktreeDocument {
        let key = WorkspaceKey(device: item.device, workspace: item.workspace)
        guard let branch = item.branch, let checkout = item.checkout, let path = item.path,
              let doc = try await worktreeFiles(key, FileQuery(action: .read, branch: branch,
                                                                checkout: checkout, path: path)).document,
              doc.path == path else { throw ContextIssue("File unavailable.") }
        return doc
    }

    func checkContext(_ item: DraftContext) async throws {
        let key = WorkspaceKey(device: item.device, workspace: item.workspace)
        switch item.kind {
        case .terminal: return // Frozen output is independent of the live terminal.
        case .file:
            guard try await contextFile(item).revision == item.revision else {
                throw ContextIssue("\(item.label) changed. Reopen in Files and select again.")
            }
        case .chat:
            guard let pane = item.pane, let epoch = item.epoch,
                  try await contextAnswer(key, pane: pane).epoch == epoch else {
                throw ContextIssue("Chat changed. Select it again or remove the reference.")
            }
        case .pr:
            guard let ws = machines.first(where: { $0.id == key.device })?.home?.workspaces.first(where: { $0.id == key.workspace }),
                  let number = item.number, let repo = ws.github,
                  item.url?.lowercased() == "https://\(repo.host)/\(repo.owner)/\(repo.repo)/pull/\(number)".lowercased()
            else { throw ContextIssue("PR repository changed. Choose the PR again.") }
            let current = try await contextPull(ws, number: number)
            guard current.merge?.headOid == item.revision else {
                throw ContextIssue("PR head changed. Review and refresh the reference.")
            }
        }
    }

    func checkDestination(_ key: PaneKey, workspace: String, epoch: String) async throws {
        let ws = WorkspaceKey(device: key.device, workspace: workspace)
        guard try await contextAnswer(ws, pane: key.pane).epoch == epoch else {
            throw ContextIssue("Destination changed. Reopen the chat.")
        }
    }
}

enum ContextChoice {
    case files(CheckoutFiles, SourceTarget?)
    case chat(ChatItem)
    case pull(UInt64)
    case terminal(String, String, String)
}

struct ContextResult {
    let title: String
    let detail: String
    let choice: ContextChoice
}

@MainActor
struct ContextScope {
    let fleet: Fleet
    let owner: ChatItem
    let epoch: String
    var key: WorkspaceKey { WorkspaceKey(device: owner.key.device, workspace: owner.workspace.id) }
    var origin: String { "\(owner.computer.name) · \(owner.workspace.label)" }

    func item(_ kind: DraftContext.Kind, _ label: String) -> DraftContext {
        DraftContext(device: key.device, workspace: key.workspace, destinationEpoch: epoch,
                     kind: kind, label: label, origin: origin)
    }

    func ownsPull(_ item: DraftContext) -> Bool {
        guard owner.workspace.id == item.workspace, let repo = owner.workspace.github,
              let number = item.number else { return false }
        return item.url?.lowercased() == "https://\(repo.host)/\(repo.owner)/\(repo.repo)/pull/\(number)".lowercased()
    }

    func files() async throws -> CheckoutFiles {
        guard let files = await fleet.fileAccess(key, branch: owner.workspace.branch) else {
            throw ContextIssue("Files unavailable. Check the connection, branch and computer version.")
        }
        return files
    }

    func results(_ kind: DraftContext.Kind?, query: String) async throws -> [ContextResult] {
        let workspace = owner.workspace
        if kind == .terminal {
            return workspace.terminals.flatMap { terminal in
                terminal.panes.map { pane in
                    let name = pane.label ?? terminal.label
                    return ContextResult(title: name, detail: "\(terminal.label) · \(pane.pane)",
                                         choice: .terminal(pane.pane, terminal.tab, name))
                }
            }
        }
        if kind == .pr {
            guard let repo = workspace.github else { throw ContextIssue("No GitHub repository for this workspace.") }
            let generation = GitHubDirect.shared.signOuts
            let result = await GitHubReads.reader.repositoryItems(host: repo.host, owner: repo.owner, repo: repo.repo,
                                                                   source: fleet.gitHubLenders)
            guard generation == GitHubDirect.shared.signOuts else { throw ContextIssue("GitHub account changed.") }
            var choices: [ContextResult] = []
            let linked = workspace.pullRequest?.number
            if case let .found(list) = result {
                for pr in list.pulls where pr.number > 0 && pr.matches(query) {
                    let number = UInt64(pr.number)
                    choices.append(ContextResult(title: pr.label, detail: "\(repo.owner)/\(repo.repo)" + (linked == number ? " · linked" : ""),
                                                 choice: .pull(number)))
                }
            } else if UInt64(query) == nil { throw ContextIssue("Cannot load PRs. Check GitHub sign-in.") }
            for number in [UInt64(query), linked].compactMap({ $0 }) where String(number).hasPrefix(query) || query.isEmpty {
                if !choices.contains(where: { $0.title.hasPrefix("#\(number) ") }) {
                    choices.insert(ContextResult(title: "#\(number) " + (linked == number ? "Linked PR" : "Look up PR"),
                                                 detail: "\(repo.owner)/\(repo.repo)", choice: .pull(number)), at: 0)
                }
            }
            if let linked, let i = choices.firstIndex(where: { $0.title.hasPrefix("#\(linked) ") }) {
                let entry = choices.remove(at: i)
                choices.insert(entry, at: 0)
            }
            return choices
        }
        let chats = fleet.chatItems.filter {
            $0.key.device == key.device && $0.key != owner.key && (query.isEmpty || $0.chat.title.localizedCaseInsensitiveContains(query))
        }.map { ContextResult(title: $0.chat.title, detail: "Chat · \($0.workspace.label) · \($0.key.pane)", choice: .chat($0)) }
        if kind == .chat { return chats }
        do {
            let files = try await files()
            var req = files.query(query.isEmpty ? .list : .name)
            req.query = query
            let results = try await fleet.worktreeFiles(key, req)
            let paths = results.entries.filter { !$0.directory }.prefix(8).map {
                ContextResult(title: $0.path, detail: "File · \(files.branch)", choice: .files(files, SourceTarget(path: $0.path)))
            }
            return Array(paths.prefix(2)) + Array(chats.prefix(2)) + Array(paths.dropFirst(2)) + Array(chats.dropFirst(2))
                + [ContextResult(title: "Browse Files", detail: results.partial || results.more ? "More results" : origin, choice: .files(files, nil))]
        } catch {
            if !chats.isEmpty { return chats }
            throw error
        }
    }
}

/// Snapshot the selected row, even if the pane is reused while the sheet is open.
struct PromptDestination: Hashable, Sendable {
    let key: PaneKey
    let pin: Fingerprint
    let workspace: String
    let epoch: String?

    @MainActor
    func checkedEpoch(current: Self?, outbox: PhoneOutbox) throws -> String {
        guard self == current, let epoch, !epoch.isEmpty else {
            throw ContextIssue("Reconnect or update the computer and select the chat again.")
        }
        guard outbox.canSendContext(key, pin) else {
            throw ContextIssue("Check the outbox and send earlier messages first.")
        }
        return epoch
    }
}

extension ChatItem {
    var promptDestination: PromptDestination {
        PromptDestination(key: key, pin: computer.fingerprint, workspace: workspace.id,
                          epoch: chat.summary?.epoch)
    }
}

extension Fleet {
    func validateRecipient(_ recipient: PromptDestination) throws -> String {
        let current = chatItems.first { $0.key == recipient.key }?.promptDestination
        return try recipient.checkedEpoch(current: current, outbox: outbox)
    }

    func sendPrivatePrompt(_ text: String, to recipient: PromptDestination) async throws -> String? {
        let epoch = try validateRecipient(recipient)
        try await checkDestination(recipient.key, workspace: recipient.workspace, epoch: epoch)
        return try await call(recipient.key.device) { client, token in
            // Acquiring the session can suspend. Check the queue again after it returns.
            try Task.checkCancellation()
            let checked = try await self.validateRecipient(recipient)
            return try await client.command(.prompt(text: text), pane: recipient.key.pane,
                                            bearer: token, contextEpoch: checked)
        }
    }
}
