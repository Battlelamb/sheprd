import SheprdGitHub
import SheprdRemoteCore
import SwiftUI

@MainActor @Observable
final class ReviewDrafts {
    private(set) var session = ReviewDraftSession()
    var stale = false
    var blocked = false
    var saved: Date?
    var warning: String?
    var data = ReviewDraft() { didSet { persist() } }
    var notes: [HostedReview.Inline] {
        get { data.notes }
        set { data.notes = newValue }
    }
    var summary: String {
        get { data.summary }
        set { data.summary = newValue }
    }
    var uncertain: Bool {
        get { data.uncertain }
        set { data.uncertain = newValue }
    }
    private var bound: HostedReview?
    private var currentRevision: String?
    private var epoch = 0
    private var version = 0

    func bind(_ review: HostedReview, restored: ReviewDraft?, persistent: Bool, epoch: Int) {
        let firstRestore = persistent && session.needsRestore(for: review)
        if currentRevision != review.revision || firstRestore { verdict = .comment }
        let returning = bound == nil && persistent
        currentRevision = review.revision
        let next = session.bind(review, current: data, persistent: persistent, restored: restored)
        self.epoch = epoch
        // An empty first bind must never delete a draft after a failed read.
        bound = nil
        let changed = next != data
        if changed { data = next }
        bound = persistent ? review : nil
        if returning { warning = nil }
        if firstRestore {
            if next != restored && (next.hasFeedback || next.uncertain) { persist() }
        } else if changed || returning {
            persist()
        }
    }

    private func persist() {
        guard let bound else { return }
        version += 1
        let ticket = version
        Task {
            guard version == ticket else { return }
            do { try await ReviewArchive.shared.save(data, for: bound, epoch: epoch) }
            catch { warning = "Could not save this draft. Keep this screen open." }
        }
    }
    var verdict = HostedReview.Verdict.comment
    var replies: [String: String] = [:]
    var editing: HostedReview?
    var title = ""
    var body = ""
    var reviewer = ""

    func clearReview() {
        notes.removeAll()
        data.stale.removeAll()
        summary = ""
        verdict = .comment
    }
}

private enum ReviewPage: String, Identifiable {
    case checks = "Checks", files = "Files changed", threads = "Review threads"
    case review = "Submit review", manage = "Manage pull request"
    var id: String { rawValue }
}

struct HostedReviewSections: View {
    let review: HostedReview
    let files: PullRequestFiles?
    let checkouts: PullRequestCheckouts?
    let drafts: ReviewDrafts
    @Binding var busy: Bool
    let merging: Bool
    let reload: () async -> Void
    @State private var page: ReviewPage?
    @State private var outcome: ReviewOutcome?

    var body: some View {
        Section {
            Label("@\(review.login) · \(review.permission.lowercased()) · \(review.head.prefix(10))", systemImage: "person.crop.circle")
                .font(.subheadline)
            if review.fork {
                Text("Fork · Actions use permissions on the base repository. No changes are pushed to the fork.")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            if !review.writer {
                Text("Merging and rerunning jobs require write access. GitHub also checks token permissions.")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            let failing = review.checks.filter(\.failed).count
            row(.checks, "checklist", failing > 0 ? "\(failing) failed" : "\(review.checks.count) checks")
            row(.files, "doc.on.doc", "\(review.files.values.filter { $0 == "VIEWED" }.count)/\(review.files.count) viewed")
            row(.threads, "bubble.left.and.bubble.right", "\(review.threads.filter { !$0.resolved }.count) open")
            if review.open {
                row(.review, "square.and.pencil", drafts.data.hasFeedback ? "\(drafts.notes.count + drafts.data.stale.count) pending" : "GitHub")
            }
            if review.state != "MERGED" { row(.manage, "slider.horizontal.3", "") }
            if review.incomplete || files?.truncated == true {
                Text("Partial results. Open GitHub for the complete diff, checks and conversations.").font(.footnote)
            }
            if drafts.stale { Text("Last known revision. Pull to refresh before writing.") }
            if let saved = drafts.saved {
                Text("Saved \(saved, style: .relative) ago · \(files?.files.filter { !$0.diff.lines.isEmpty }.count ?? 0) patches")
            }
            if !drafts.data.stale.isEmpty { Text("Some comments need new lines in Submit review.") }
            if let warning = drafts.warning { Text(warning) }
            if drafts.blocked { Text("This account or comparison differs from the published pull request. Open the latest review from GitHub.") }
            if busy { ProgressView("Checking revision and updating GitHub…") }
            if let outcome { Text(outcome.message).font(.footnote) }
        }
        .disabled(merging)
        .sheet(item: $page) { selected in
            NavigationStack {
                ReviewTools(
                    page: selected, review: review, files: files, checkouts: checkouts,
                    drafts: drafts, busy: $busy, outcome: $outcome, reload: reload
                )
                .navigationTitle(selected.rawValue)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Done") { page = nil }.disabled(busy) }
                }
            }
            .interactiveDismissDisabled(busy)
        }
    }

    private func row(_ page: ReviewPage, _ icon: String, _ subtitle: String) -> some View {
        Button { self.page = page } label: {
            HStack {
                Label(page.rawValue, systemImage: icon)
                Spacer()
                Text(subtitle).font(.footnote).foregroundStyle(.secondary)
                Image(systemName: "chevron.forward").font(.caption).foregroundStyle(.tertiary)
            }
        }
    }
}

private struct Proposal: Identifiable {
    let id = UUID()
    let snapshot: HostedReview
    let action: HostedReview.Action
    let title: String
    let preview: String
}

private struct ReviewTools: View {
    @Environment(AppModel.self) private var model
    let page: ReviewPage
    let review: HostedReview
    let files: PullRequestFiles?
    let checkouts: PullRequestCheckouts?
    @Bindable var drafts: ReviewDrafts
    @Binding var busy: Bool
    @Binding var outcome: ReviewOutcome?
    let reload: () async -> Void
    @State private var proposal: Proposal?
    @State private var log: HostedReview.Check?
    @State private var selectedFile: PullRequestFile?
    @State private var fileHead = ""
    @State private var replacing: ReviewDraft.Orphan?
    @State private var hideViewed = false

    var body: some View {
        List {
            Section {
                ReviewDestination(account: review.login, target: review.destination, head: review.head)
                if busy { ProgressView("Verifying revision and sending…") }
                if let outcome { Text(outcome.message).font(.footnote) }
                if drafts.stale { Text("Refresh failed. Drafts remain on this phone. Pull to try again.") }
                if drafts.uncertain {
                    Button("I checked GitHub · Refresh") {
                        Task { await reload(); if !drafts.stale { drafts.uncertain = false } }
                    }
                }
                if review.pending {
                    Text("You have a pending review on GitHub. Finish it there before submitting or replying here.")
                }
            }
            Group {
                switch page {
                case .checks: checks
                case .files: patches
                case .threads: threads
                case .review: submission
                case .manage: management
                }
            }.disabled(busy)
        }
        .refreshable { if !busy { await reload() } }
        .sheet(item: $proposal) { item in
            NavigationStack {
                Form {
                    ReviewDestination(account: item.snapshot.login, target: item.snapshot.destination, head: item.snapshot.head)
                    Text(item.preview).textSelection(.enabled)
                    if !review.matchesRevision(item.snapshot) {
                        Text("New commits arrived. Review the new revision before confirming.")
                    } else {
                        Button(item.title, role: item.action == .close(true) ? .destructive : nil) { send(item) }
                            .disabled(busy || drafts.uncertain || drafts.stale || drafts.blocked)
                    }
                }
                .navigationTitle("Confirm on GitHub")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Cancel") { proposal = nil } }
                }
            }
        }
        .sheet(isPresented: Binding(get: { log != nil }, set: { if !$0 { log = nil } })) {
            if let log, review.checks.contains(log) {
                ReviewLog(review: review, check: log, checkouts: checkouts)
            } else {
                Text("The check changed. Reopen the latest run.")
            }
        }
        .sheet(item: $selectedFile) { file in
            if fileHead == review.revision {
                ReviewPatch(file: file, head: review.head, revision: fileHead, replacing: replacing, drafts: drafts, canComment: review.open && review.files[file.id] != nil)
            } else {
                ContentUnavailableView("Revision changed", systemImage: "arrow.clockwise", description: Text("Reopen the file to review its latest patch."))
            }
        }
        .safeAreaInset(edge: .bottom) {
            if busy { ProgressView("Updating GitHub…").padding().background(.regularMaterial, in: Capsule()) }
        }
    }

    private func offer(_ title: String, _ action: HostedReview.Action, _ preview: String) -> some View {
        Button(title) { proposal = Proposal(snapshot: review, action: action, title: title, preview: preview) }
            .disabled(!review.permits(action, confirmed: review) || drafts.uncertain || drafts.stale || drafts.blocked || busy)
    }

    private func send(_ item: Proposal) {
        guard !busy, !drafts.uncertain, !drafts.stale, !drafts.blocked, review.matchesRevision(item.snapshot) else { return }
        proposal = nil
        busy = true
        outcome = nil
        let epoch = GitHubDirect.shared.signOuts
        Task {
            defer { busy = false }
            guard epoch == GitHubDirect.shared.signOuts else { return }
            let result = await GitHubReads.reader.submit(item.action, confirmed: item.snapshot, source: model.fleet.gitHubLenders)
            guard epoch == GitHubDirect.shared.signOuts else { return }
            outcome = result
            drafts.uncertain = result == .uncertain
            if result == .accepted {
                switch item.action {
                case .review: drafts.clearReview()
                case let .reply(id, _): drafts.replies[id] = nil
                case .edit: drafts.editing = nil
                case .reviewer: drafts.reviewer = ""
                default: break
                }
            }
            await reload()
        }
    }

    @ViewBuilder private var checks: some View {
        if review.checks.isEmpty { Text("No checks reported for this revision.") }
        ForEach(Array(review.checks.enumerated()), id: \.offset) { _, check in
            Section {
                Label(check.name, systemImage: check.failed ? "xmark.circle" : "checklist")
                Text(check.result).font(.caption).foregroundStyle(.secondary)
                if let url = check.url { Link("Open check", destination: url) }
                if check.failed {
                    if check.job != nil { Button("View log and send privately") { log = check } }
                    if let run = check.run {
                        offer("Rerun failed jobs", .rerun(run), "\(check.name) · Run #\(run)\nReruns all failed jobs and dependencies in this run. CI minutes may be billed.")
                    } else { Text("This provider does not expose a GitHub Actions rerun.").font(.footnote) }
                }
            }
        }
    }

    @ViewBuilder private var patches: some View {
        if let files {
            Toggle("Hide viewed files", isOn: $hideViewed)
            ForEach(files.files.filter { !hideViewed || review.files[$0.id] != "VIEWED" }) { file in
                Section {
                    Button { replacing = nil; fileHead = review.revision; selectedFile = file } label: { FileRow(file: file.file) }
                    if let state = review.files[file.id] {
                        let viewed = state == "VIEWED"
                        if state == "DISMISSED" { Label("Changed since viewed", systemImage: "arrow.clockwise") }
                        offer(viewed ? "Mark unviewed" : "Mark viewed", .viewed(file.id, !viewed),
                              "\(file.id)\nSync your personal viewed state on GitHub.")
                    }
                    ForEach(review.threads.filter { $0.path == file.id }) { thread in threadSection(thread) }
                }
            }
        } else { Text("Files unavailable. Pull to refresh.") }
        if review.open { submission }
    }

    @ViewBuilder private var threads: some View {
        if review.threads.isEmpty { Text("No review conversations yet.") }
        ForEach(review.threads) { thread in Section { threadSection(thread) } }
    }

    @ViewBuilder private func threadSection(_ thread: HostedReview.Thread) -> some View {
        let location = thread.path + (thread.line.map { " · L\($0)" } ?? "")
        ReviewThreadLabel(location: location, resolved: thread.resolved, outdated: thread.outdated)
        if let file = files?.files.first(where: { $0.id == thread.path }) {
            Button("Open current patch") { replacing = nil; fileHead = review.revision; selectedFile = file }
        }
        ForEach(thread.comments) { comment in
            VStack(alignment: .leading, spacing: Tokens.Space.xs) {
                Text("@\(comment.author) · \(comment.pending ? "Pending on GitHub" : "Published")").font(.caption.bold())
                Text(comment.body).textSelection(.enabled)
            }
        }
        if thread.total > thread.comments.count { Text("More replies on GitHub.") }
        if thread.canReply && !review.pending {
            let reply = Binding(get: { drafts.replies[thread.id] ?? "" }, set: { drafts.replies[thread.id] = $0 })
            TextField("Reply on GitHub", text: reply, axis: .vertical)
            offer("Publish reply", .reply(thread.id, reply.wrappedValue), "\(location)\n\(reply.wrappedValue)")
        }
        if thread.canToggle {
            offer(thread.resolved ? "Reopen thread" : "Resolve thread", .resolve(thread.id, !thread.resolved), location)
        }
    }

    @ViewBuilder private var submission: some View {
        Section("Pending on this phone") {
            ForEach(drafts.data.stale, id: \.self) { old in
                Text("\(old.note.path) · \(old.note.side) \(old.note.line) · \(old.head.prefix(10))\n\(old.note.body)")
                    .textSelection(.enabled)
                Menu("Choose a new line") {
                    ForEach(files?.files.filter { !$0.diff.lines.isEmpty && review.files[$0.id] != nil } ?? []) { file in
                        Button(file.id) {
                            replacing = old
                            fileHead = review.revision
                            selectedFile = file
                        }
                    }
                }
                Button("Remove outdated comment", role: .destructive) { drafts.data.stale.removeAll { $0 == old } }
            }
            if drafts.notes.isEmpty && drafts.data.stale.isEmpty { Text("Add inline comments from Files changed.").foregroundStyle(.secondary) }
            ForEach(drafts.notes, id: \.self) { note in
                Text("\(note.path) · \(note.side) \(note.line)\n\(note.body)")
                Button("Remove pending comment", role: .destructive) {
                    drafts.notes.removeAll { $0 == note }
                }
            }
        }
        Section("GitHub review") {
            Picker("Decision", selection: $drafts.verdict) {
                ForEach(HostedReview.Verdict.allCases, id: \.self) { verdict in
                    if !review.own || verdict == .comment { Text(verdict.title).tag(verdict) }
                }
            }

            if review.own { Text("You can only comment on your own pull request.").font(.footnote) }
            TextField("Summary (required unless approving)", text: $drafts.summary, axis: .vertical)
            if !drafts.data.stale.isEmpty || drafts.data.revision != review.revision {
                Text("Choose a new line for each outdated comment before publishing. Check your decision again.")
            } else {
                let preview = drafts.notes.map { "\($0.path) · \($0.side) \($0.line)\n\($0.body)" }.joined(separator: "\n\n")
                offer("Publish · \(drafts.verdict.title)", .review(drafts.verdict, drafts.summary, drafts.notes),
                      "\(drafts.verdict.title)\n\(drafts.summary)\n\n\(preview)")
            }
        }
    }

    @ViewBuilder private var management: some View {
        Section("Details") {
            if let editing = drafts.editing {
                TextField("Title", text: $drafts.title)
                TextField("Description", text: $drafts.body, axis: .vertical)
                if review.title != editing.title || review.body != editing.body || review.head != editing.head {
                    Text("The original changed. Copy your edits before reloading.").textSelection(.enabled)
                } else {
                    offer("Save changes", .edit(drafts.title, drafts.body), "\(drafts.title)\n\n\(drafts.body)")
                }
                Button("Cancel edits") { drafts.editing = nil }
            } else if review.canEdit {
                Button("Edit title and description") {
                    drafts.editing = review
                    drafts.title = review.title
                    drafts.body = review.body
                }
            } else { Text("Your account cannot edit these details.") }
        }
        Section("Reviewers") {
            ForEach(review.reviewers, id: \.self) { reviewer in
                offer("Remove request · \(reviewer)", .reviewer(reviewer, remove: true), reviewer)
            }
            TextField("GitHub login or /team-slug", text: $drafts.reviewer)
                .textInputAutocapitalization(.never).autocorrectionDisabled()
            offer("Request review", .reviewer(drafts.reviewer, remove: false), "Notify \(drafts.reviewer)")
        }
        Section("Status") {
            if review.open {
                offer(review.draft ? "Mark ready for review" : "Convert to draft", .setDraft(!review.draft), review.title)
            }
            offer(review.open ? "Close pull request" : "Reopen pull request", .close(review.open), review.title)
        }
    }
}
