import SheprdGitHub
import SheprdRemoteCore
import SwiftUI

struct ReviewPatch: View {
    @Environment(\.dismiss) private var dismiss
    let file: PullRequestFile
    let head: String
    let revision: String
    let replacing: ReviewDraft.Orphan?
    let drafts: ReviewDrafts
    let canComment: Bool
    @State private var selected: Int?
    @State private var comment = ""

    var body: some View {
        NavigationStack {
            List {
                if let note = file.diff.note { Text(note) }
                if canComment { Text("Tap a line to add or edit a pending GitHub comment.").font(.footnote) }
                if file.diff.lines.isEmpty { Text("No text patch available.") }
                ForEach(Array(file.diff.lines.enumerated()), id: \.offset) { index, line in
                    if let anchor = anchor(line), canComment {
                        Button {
                            selected = index
                            comment = replacing?.note.body ?? existing(anchor)?.body ?? ""
                        } label: {
                            VStack(alignment: .leading) {
                                DiffLineRow(line: line)
                                if let note = existing(anchor) { Label(note.body, systemImage: "bubble.left").font(.footnote) }
                            }
                        }
                        .foregroundStyle(.primary)
                        .accessibilityLabel("Comment on \(anchor.side) line \(anchor.line), \(line.text)")
                    } else {
                        DiffLineRow(line: line)
                    }
                }
            }
            .navigationTitle(file.id)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("Done") { dismiss() } }
            .sheet(isPresented: Binding(get: { selected != nil }, set: { if !$0 { selected = nil } })) {
                if let selected, file.diff.lines.indices.contains(selected),
                   let anchor = anchor(file.diff.lines[selected]) {
                    NavigationStack {
                        Form {
                            Text("\(file.id) · \(anchor.side) \(anchor.line) · \(head.prefix(10))")
                            Text(file.diff.lines[selected].text).font(.footnote.monospaced())
                            if let replacing {
                                Text(replacing.note.body)
                                Button("Attach to this line") {
                                    if drafts.data.attach(replacing, to: anchor, revision: revision) {
                                        self.selected = nil
                                        dismiss()
                                    }
                                }.disabled(existing(anchor) != nil || drafts.data.revision != revision)
                                if existing(anchor) != nil { Text("This line already has a pending comment.") }
                            } else {
                                TextField("Pending comment", text: $comment, axis: .vertical)
                                Text("Only on this phone until you publish the review.").font(.footnote)
                                Button("Save pending comment") {
                                    if let old = existing(anchor) { drafts.notes.removeAll { $0 == old } }
                                    drafts.notes.append(.init(path: file.id, line: anchor.line, side: anchor.side, body: comment))

                                    self.selected = nil
                                }
                                .disabled(comment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
                                          drafts.data.revision != revision || (drafts.notes.count + drafts.data.stale.count >= 50 && existing(anchor) == nil))
                            }
                        }
                        .navigationTitle("Inline review")
                        .navigationBarTitleDisplayMode(.inline)
                        .toolbar { Button("Cancel") { self.selected = nil } }
                    }
                }
            }
        }
    }

    private func anchor(_ line: DiffLine) -> HostedReview.Inline? {
        guard let number = line.new ?? line.old, number > 0, line.kind != .meta, line.kind != .hunk else { return nil }
        return .init(path: file.id, line: Int(number), side: line.new == nil ? "LEFT" : "RIGHT", body: "")
    }

    private func existing(_ anchor: HostedReview.Inline) -> HostedReview.Inline? {
        drafts.notes.first { $0.path == anchor.path && $0.side == anchor.side && $0.line == anchor.line }
    }
}

struct ReviewLog: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let review: HostedReview
    let check: HostedReview.Check
    let checkouts: PullRequestCheckouts?
    @State private var prompt = ""
    @State private var ready = false
    @State private var recipient: String?
    @State private var sending = false
    @State private var problem: String?

    private var chats: [ChatItem] {
        model.fleet.chatItems.filter { checkouts?.carries($0.workspace) == true }
    }

    var body: some View {
        NavigationStack {
            Form {
                if !ready {
                    ProgressView("Fetching failed job log…")
                } else if !prompt.isEmpty || problem == nil {
                    Section("Private message · No GitHub post") {
                        TextEditor(text: $prompt).font(.footnote.monospaced()).frame(minHeight: 180)
                    }
                    Section("Workspace chat") {
                        if chats.isEmpty { Text("Open a chat in a checkout of this pull request first.") }
                        ForEach(chats) { item in
                            Button {
                                recipient = item.id
                            } label: {
                                HStack {
                                    Text("\(item.chat.title) · \(item.computer.name) · \(item.workspace.label)")
                                    if recipient == item.id { Image(systemName: "checkmark") }
                                }
                            }
                        }
                    }
                    if let chat = chats.first(where: { $0.id == recipient }) {
                        Button("Send privately to \(chat.chat.title)") { send(chat) }
                            .disabled(sending || prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                    if sending { ProgressView("Sending to agent…") }
                }
                if let problem { Text(problem) }
            }
            .navigationTitle(check.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("Close") { dismiss() } }
            .task(id: review.head) {
                ready = false
                guard let job = check.job else { return }
                let text = await GitHubReads.reader.reviewLog(job, for: review, source: model.fleet.gitHubLenders)
                guard !Task.isCancelled else { return }
                if let text, !text.isEmpty {
                    prompt = checkPrompt(check: check.name, excerpt: text)
                } else {
                    problem = "Log unavailable or expired. Check Actions access and try again."
                }
                ready = true
            }
        }
    }

    private func send(_ item: ChatItem) {
        let text = prompt
        sending = true
        Task {
            defer { sending = false }
            do {
                let rejected = try await model.fleet.call(item.computer.device) { client, token in
                    try await client.command(.prompt(text: text), pane: item.chat.pane, bearer: token)
                }
                if let rejected { problem = rejected } else { dismiss() }
            } catch { problem = "Could not confirm delivery. Check the chat before resending." }
        }
    }
}
