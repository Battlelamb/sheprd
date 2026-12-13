import SheprdRemoteCore
import SwiftUI

struct GitReview: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let key: WorkspaceKey
    @Bindable var git: WorkspaceGit
    let page: WorkspaceGit.Page
    @State private var discarding = false

    private func send(_ r: GitRequest) { git.send(r, model.fleet, key) }

    var body: some View {
        List {
            if let s = git.status {
                Section {
                    Text("\(s.worktree) · \(s.branch) · \(s.head.prefix(8))")
                    if git.busy { ProgressView(git.step) }
                    if !git.notice.isEmpty { Text(git.notice).foregroundStyle(.secondary) }
                }
                Group {
                    switch page {
                    case .commit: commit(s)
                    case .remote(let purpose): remote(s, purpose)
                    case .history: history
                    case .detail(let item):
                        Section(item.subject) { patch }
                        Button("Back to history") { git.page = .history }
                    case let .file(file, staged): review(file, staged, s)
                    }
                }.disabled(git.busy)
            }
        }
        .navigationTitle("Review changes")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Done") { dismiss() } } }
        .interactiveDismissDisabled(git.busy)
    }

    @ViewBuilder private var patch: some View {
        ForEach(Array(git.patch.components(separatedBy: "\n").enumerated()), id: \.offset) { _, line in
            Text(verbatim: line).font(.system(.footnote, design: .monospaced))
                .foregroundStyle(line.hasPrefix("+") ? Tokens.ToneInk.ready : line.hasPrefix("-") ? Tokens.ToneInk.attention : Color.primary)
                .listRowSeparator(.hidden).textSelection(.enabled)
        }
    }

    @ViewBuilder private func review(_ file: GitEntry, _ staged: Bool, _ s: GitStatus) -> some View {
        Section(staged ? "Staged · \(file.path)" : "Working tree · \(file.path)") { patch }
        if let r = s.reviewAction(path: file.path, staged: staged, snapshot: s.snapshot), !git.locked {
            Button(staged ? "Unstage file" : "Stage file") { send(r) }
            if !staged {
                let deletion = file.unstaged == "?"
                Button(deletion ? "Delete untracked file…" : "Discard unstaged edits…", role: .destructive) {
                    discarding = true
                }
                .confirmationDialog("Discard \(file.path)?", isPresented: $discarding, titleVisibility: .visible) {
                    Button(deletion ? "Delete file" : "Discard edits", role: .destructive) {
                        var r = git.request(.discard)
                        r.paths = [file.path]
                        send(r)
                    }
                } message: {
                    Text(deletion ? "Git has no copy. This cannot be undone." : "Staged changes stay intact. Unstaged edits will be lost.")
                }
            }
        }
    }

    @ViewBuilder private func commit(_ s: GitStatus) -> some View {
        Section("Staged · \(s.staged.count)") {
            ForEach(s.staged, id: \.path) { file in
                Button(file.path) {
                    var r = git.request(.diff)
                    r.paths = [file.path]
                    r.staged = true
                    git.patch = ""
                    git.page = .file(file, true)
                    send(r)
                }
            }
            Text("\(s.unstaged.count) unstaged changes excluded").foregroundStyle(.secondary)
        }
        Section("Commit as \(s.author)") {
            TextField("Commit message", text: $git.message, axis: .vertical).lineLimit(3...10)
            Button("Generate from staged filenames") {
                git.message = "Update " + s.staged.prefix(3).map { ($0.path as NSString).lastPathComponent }.joined(separator: ", ")
            }.disabled(!git.message.isEmpty)
            Text("Local commit only. Hooks and signing run on the computer.")
            Button("Commit staged files") {
                var r = git.request(.commit)
                r.message = git.message
                send(r)
            }.buttonStyle(.borderedProminent)
                .disabled(git.locked || git.message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || git.message.utf8.count > 4096)
        }
    }

    @ViewBuilder private var history: some View {
        Section("History") {
            ForEach(git.history) { item in
                Button {
                    var r = git.request(.detail)
                    r.revision = item.id
                    git.patch = ""
                    git.page = .detail(item)
                    send(r)
                } label: {
                    VStack(alignment: .leading) {
                        Text(item.subject)
                        Text("\(item.id.prefix(8)) · \(item.author) · \(item.date)").font(.caption)
                    }
                }
            }
            if git.offset > 0 { Button("Newer commits") { loadPage(git.offset - 30) } }
            if git.history.count == 30 { Button("Older commits") { loadPage(git.offset + 30) } }
        }
    }
    private func loadPage(_ offset: Int) {
        var r = git.request(.history)
        r.offset = offset
        send(r)
    }

    @ViewBuilder private func remote(_ s: GitStatus, _ purpose: GitAction) -> some View {
        if purpose == .create {
            Section("Published branches · GitHub") {
                TextField("Base (repository default)", text: $git.base)
                TextField("Head (\(s.destination))", text: $git.head)
                Button("Check branches and existing PRs") {
                    git.preview = nil
                    var r = git.request(.preview)
                    r.purpose = .create
                    r.base = git.base
                    r.head = git.head
                    send(r)
                }
            }.textInputAutocapitalization(.never).autocorrectionDisabled()
        }
        if let p = git.preview, purpose != .create || (git.base == p.baseRef && git.head == p.headRef) {
            Section("GitHub · @\(p.account)") {
                Text("Head · \(p.headRepository)/\(p.headRef) · \(p.headOid.isEmpty ? "new" : String(p.headOid.prefix(10)))")
                if purpose == .create {
                    Text("Base · \(p.baseRepository)/\(p.baseRef) · \(p.baseOid.prefix(10))")
                    Text("Only published commits are included.")
                    TextField("Title", text: $git.title, axis: .vertical)
                    TextField("Description", text: $git.description, axis: .vertical).lineLimit(3...12)
                    Button("Generate from branches") {
                        git.title = p.headRef.replacingOccurrences(of: "-", with: " ")
                        git.description = "Merge \(p.headRepository):\(p.headRef) into \(p.baseRepository):\(p.baseRef)."
                    }.disabled(!git.title.isEmpty || !git.description.isEmpty)
                    Toggle("Open as draft", isOn: $git.draft)
                } else {
                    Text("Push \(s.head.prefix(10)) to \(s.remote)/\(s.destination)")
                    if purpose == .publish { Text("Set this branch as upstream.") }
                }
                Button(purpose == .create ? (git.draft ? "Create draft PR" : "Create PR") :
                    purpose == .push ? "Push reviewed commit" : "Publish branch") {
                    var r = git.request(purpose)
                    r.guard = p.guard
                    if purpose == .create {
                        r.base = p.baseRef
                        r.head = p.headRef
                        r.message = git.description
                        r.title = git.title
                        r.draft = git.draft
                    }
                    send(r)
                }.buttonStyle(.borderedProminent)
                    .disabled(git.locked || (purpose == .create && git.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            }
        }
    }
}
