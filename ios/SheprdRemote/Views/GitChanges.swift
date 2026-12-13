import Foundation
import SheprdRemoteCore
import SwiftUI

extension Fleet {
    func git(_ key: WorkspaceKey, _ request: GitRequest) async throws -> GitReply {
        try await call(key.device) { client, token in
            let id = RemoteClient.segment(key.workspace)
            return try await client.send("POST", "/api/v2/workspaces/\(id)/changes/git",
                                         body: request, bearer: token, timeout: request.action.writes ? 210 : 50)
        }
    }
}

@MainActor @Observable
final class WorkspaceGit {
    var status: GitStatus?
    var pending: String?
    var notice = ""
    var stale = false
    var step = ""
    var pull: GitPullHandoff?
    var page: Page?
    var message = ""
    var title = ""
    var description = ""
    var draft = true
    var base = ""
    var head = ""
    var preview: GitPreview?
    var history: [GitHistoryItem] = []
    var patch = ""
    var offset = 0
    var confirmation: GitRequest?
    private var owner: WorkspaceKey?
    private var generation = UUID()
    enum Page: Hashable, Identifiable {
        case commit, history, remote(GitAction), file(GitEntry, Bool), detail(GitHistoryItem)
        var id: Self { self }
    }

    var busy: Bool { !step.isEmpty }
    var locked: Bool { stale || busy || pending != nil || status?.blocked != false }
    private func slot(_ key: WorkspaceKey) -> String { "git.pending.\(key.device.utf8.count).\(key.device).\(key.workspace)" }

    func refresh(_ fleet: Fleet, _ key: WorkspaceKey) async {
        guard !busy, !DemoFleet.owns(key.device) else { return }
        if owner != key {
            owner = key
            notice = ""
            status = nil
            stale = false
            pull = nil
            message = ""
            title = ""
            description = ""
            page = nil
        }
        let stamp = UUID()
        generation = stamp
        pending = UserDefaults.standard.string(forKey: slot(key))
        let answer = try? await fleet.git(key, GitRequest(.status))
        guard generation == stamp, !Task.isCancelled else { return }
        if status?.snapshot != answer?.status?.snapshot {
            page = nil
            preview = nil
            confirmation = nil
        }
        stale = answer == nil && status != nil
        if !stale { status = answer?.status?.version == 1 ? answer?.status : nil }
        if let answer, answer.failed { notice = answer.message }
    }

    func request(_ action: GitAction) -> GitRequest {
        GitRequest(action, snapshot: status?.snapshot ?? "")
    }

    func send(_ r: GitRequest, _ fleet: Fleet, _ key: WorkspaceKey) {
        guard !busy, key == owner else { return }
        let defaults = UserDefaults.standard
        if r.action.writes {
            guard !locked, status?.snapshot == r.snapshot, defaults.string(forKey: slot(key)) == nil else {
                notice = "Refresh Git state before continuing."
                return
            }
            pending = r.id
            defaults.set(r.id, forKey: slot(key))
        }
        generation = UUID()
        step = switch r.action {
        case .commit: "Committing staged changes · Check signing on the computer"
        case .preview: "Checking GitHub account and refs"
        case .receipt: "Looking up operation"
        case .create: "Creating pull request"
        case .push, .publish: "Pushing reviewed commit"
        case .fetch: "Fetching remote branches"
        case .fastForward: "Fast-forwarding checkout"
        case .diff, .detail, .history: "Reading changes"
        default: "Updating files"
        }
        notice = ""
        let resolving = r.action.writes || r.action == .receipt
        Task {
            do {
                let reply = try await fleet.git(key, r)
                if resolving, !reply.unknown, defaults.string(forKey: slot(key)) == r.id {
                    defaults.removeObject(forKey: slot(key))
                    pending = nil
                }
                if let value = reply.pull, value.valid { pull = value }
                if resolving {
                    if !reply.failed, r.action == .commit { message = "" }
                    if !reply.failed, r.action == .create {
                        title = ""
                        description = ""
                        draft = true
                    }
                    page = nil
                    preview = nil
                    status = nil
                    notice = reply.message
                } else if reply.failed {
                    notice = reply.message
                } else {
                    switch r.action {
                    case .history: history = reply.history; offset = r.offset
                    case .detail, .diff: patch = reply.message
                    case .preview:
                        preview = reply.preview
                        if let p = preview { base = p.baseRef; head = p.headRef }
                        if reply.pull != nil { page = nil; notice = reply.message }
                    default: break
                    }
                }
            } catch {
                notice = resolving ? "Outcome unknown. Check the operation before continuing." : error.localizedDescription
                if resolving { page = nil }
            }
            step = ""
            if resolving { await refresh(fleet, key) }
        }
    }

    func acknowledge(_ key: WorkspaceKey) {
        UserDefaults.standard.removeObject(forKey: slot(key))
        pending = nil
        status = nil
        notice = "Refresh after checking the computer."
    }
}

struct GitChanges: View {
    @Environment(AppModel.self) private var model
    let key: WorkspaceKey
    let label: String
    let computer: String
    @Bindable var git: WorkspaceGit
    @State private var acknowledge = false

    private func send(_ r: GitRequest) { git.send(r, model.fleet, key) }
    private func refresh() { Task { await git.refresh(model.fleet, key) } }

    var body: some View {
        Section {
            if let status = git.status {
                VStack(alignment: .leading, spacing: 4) {
                    Text(label).font(.headline)
                    Text("\(computer) · \(status.worktree) · \(status.branch) · \(status.head.prefix(8))")
                    Text(status.upstream.isEmpty ? "No upstream" :
                        "\(status.remote)/\(status.destination) · ↑\(status.ahead) ↓\(status.behind)")
                        .foregroundStyle(.secondary)
                }
                .font(.subheadline)
                if status.blocked {
                    Text("Git operation or conflicts in progress. Resolve on \(computer), then refresh.")
                }
            }
            if git.stale { Text("Last known files · Refresh to enable Git actions.") }
            if git.busy { ProgressView(git.step) }
            if !git.notice.isEmpty { Text(git.notice).font(.subheadline) }
            if let id = git.pending, !git.busy {
                Button("Check operation · No retry") {
                    var r = GitRequest(.receipt)
                    r.id = id
                    send(r)
                }
                Button("I checked the outcome on the computer…") { acknowledge = true }
            }
            if let pull = git.pull {
                NavigationLink("Open \(pull.baseRepository) #\(pull.number)") {
                    GitPullDestination(handoff: pull)
                }
            }
            Button("Refresh Git", systemImage: "arrow.clockwise", action: refresh).disabled(git.busy)
        }
        .confirmationDialog("Clear the pending operation after checking the computer?", isPresented: $acknowledge) {
            Button("Clear locally", role: .destructive) { git.acknowledge(key); refresh() }
        }
        .sheet(item: $git.page) { page in
            NavigationStack {
                GitReview(key: key, git: git, page: page)
            }
        }
        .confirmationDialog("Review file changes", isPresented: Binding(
            get: { git.confirmation != nil }, set: { if !$0 { git.confirmation = nil } }
        ), presenting: git.confirmation) { r in
            Button(r.action == .stage ? "Stage files" : "Unstage files") { send(r) }
        } message: { r in Text(r.paths.joined(separator: "\n")) }

        if let s = git.status {
            if s.files.isEmpty { Section { Label("Working tree is clean", systemImage: "checkmark.circle") } }
            let conflicts = s.files.filter(\.conflict)
            if !conflicts.isEmpty {
                Section("Conflicts") {
                    ForEach(conflicts, id: \.path) { f in file(f, false, s) }
                }
            }
            group(s.staged, true, s)
            group(s.unstaged, false, s)
            Section {
                if !s.staged.isEmpty {
                    Button("Review commit · \(s.staged.count) staged") { git.page = .commit }
                        .buttonStyle(.borderedProminent).disabled(git.locked)
                }
                Button("Commit history", systemImage: "clock.arrow.circlepath") {
                    git.history = []
                    git.page = .history
                    send(git.request(.history))
                }.disabled(git.busy)
                if s.github && (s.canPush || s.upstream.isEmpty) {
                    let publish = s.upstream.isEmpty
                    Button(publish ? "Publish branch…" : "Push \(s.ahead) commits…") {
                        remote(publish ? .publish : .push)
                    }.disabled(git.locked)
                }
                if s.github {
                    Button("Open or create pull request…") { remote(.create) }.disabled(git.locked)
                }
                Menu("Remote", systemImage: "arrow.triangle.2.circlepath") {
                    Button("Fetch \(s.remote)") { send(git.request(.fetch)) }
                    Button("Pull · Fetch and review first") { send(git.request(.fetch)) }
                    Button("Sync · Fetch and choose next step") { send(git.request(.fetch)) }
                    Button("Fast-forward to \(s.tip.prefix(8))") { send(git.request(.fastForward)) }
                        .disabled(!s.canAdvance)
                }.disabled(git.locked)
                if s.behind > 0 {
                    Text(s.ahead > 0 ? "Diverged. Inspect history on the computer." :
                        s.canAdvance ? "Use Remote → Fast-forward to pull \(s.behind) commits." : "Finish local edits before pulling.")
                }
                if !s.github { Text("GitHub publishing is off. The computer owner can enable github_publish under [remote] in the config file.").font(.footnote) }
            }
        }
    }

    private func remote(_ action: GitAction) {
        git.preview = nil
        git.page = .remote(action)
        if action != .create {
            var r = git.request(.preview)
            r.purpose = action
            send(r)
        }
    }

    @ViewBuilder private func group(_ files: [GitEntry], _ staged: Bool, _ status: GitStatus) -> some View {
        if !files.isEmpty {
            Section {
                ForEach(files, id: \.path) { f in file(f, staged, status) }
            } header: {
                HStack {
                    Text("\(staged ? "Staged" : "Unstaged") · \(files.count)")
                    Spacer()
                    Button(staged ? "Unstage all" : "Stage all") {
                        var r = git.request(staged ? .unstage : .stage)
                        r.paths = files.map(\.path)
                        git.confirmation = r
                    }.disabled(git.locked)
                }
            }
        }
    }

    private func file(_ file: GitEntry, _ staged: Bool, _ status: GitStatus) -> some View {
        HStack {
            Button {
                git.patch = ""
                git.page = .file(file, staged)
                var r = git.request(.diff)
                r.paths = [file.path]
                r.staged = staged
                send(r)
            } label: {
                VStack(alignment: .leading) {
                    Text((file.path as NSString).lastPathComponent).foregroundStyle(.primary)
                    Text("\(staged ? file.staged : file.unstaged) · \(file.path)")
                        .foregroundStyle(.secondary).font(.caption)
                }
            }.frame(maxWidth: .infinity, alignment: .leading).disabled(git.busy)
            if let action = status.reviewAction(path: file.path, staged: staged, snapshot: status.snapshot) {
                Button(staged ? "Unstage" : "Stage") { send(action) }
                    .disabled(git.locked).accessibilityLabel("\(staged ? "Unstage" : "Stage") \(file.path)")
            }
        }.buttonStyle(.borderless)
    }
}
