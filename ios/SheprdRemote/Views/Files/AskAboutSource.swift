import SheprdRemoteCore
import SwiftUI

struct AskAboutSource: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let files: CheckoutFiles
    let doc: WorktreeDocument
    let range: ClosedRange<Int>
    let excerpt: String
    @State private var agents: [AgentChoice] = []
    @State private var pane = ""
    @State private var agent = ""
    @State private var question = ""
    @State private var focused = false
    @State private var sending = false
    @State private var newChat = false
    @State private var problem: String?

    private var chats: [ChatItem] {
        model.fleet.chatItems.filter { $0.computer.device == files.key.device && $0.workspace.id == files.key.workspace }
    }

    var body: some View {
        NavigationStack {
            Form {
                Picker("Destination", selection: $newChat) {
                    Text("Existing chat").tag(false)
                    Text("New agent").tag(true)
                }.pickerStyle(.segmented)
                if newChat {
                    Picker("Agent", selection: $agent) {
                        ForEach(agents) { Text($0.name).tag($0.id) }
                    }
                } else {
                    Picker("Chat", selection: $pane) {
                        Text("Choose a chat").tag("")
                        ForEach(chats, id: \.chat.pane) { Text($0.chat.title).tag($0.chat.pane) }
                    }
                }
                Section("\(files.branch) · \(doc.path) · \(range.lowerBound)–\(range.upperBound)") {
                    Text(excerpt).font(.caption.monospaced()).textSelection(.enabled)
                }
                ComposerField(placeholder: "Ask about these lines", text: $question, focused: $focused) { _ in }
                if sending { ProgressView("Checking source and sending") }
                if let problem { Text(problem).foregroundStyle(.red) }
            }
            .disabled(sending)
            .interactiveDismissDisabled(sending)
            .navigationTitle("Ask agent")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() }.disabled(sending) }
                ToolbarItem(placement: .confirmationAction) {
                    Button(newChat ? "Start and send" : "Send") { send() }
                        .disabled(sending || question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
                                  (newChat ? agent.isEmpty : !chats.contains { $0.chat.pane == pane }))
                }
            }
            .task {
                if chats.count == 1 { pane = chats.first?.chat.pane ?? "" }
                newChat = chats.isEmpty
                do {
                    agents = try await model.fleet.newOptions(files.key.device).agents
                    agent = agents.first?.id ?? ""
                } catch { if chats.isEmpty { problem = error.localizedDescription } }
            }
        }
    }

    private func send() {
        guard !sending else { return }
        sending = true
        problem = nil
        let key = files.key
        let prompt = "\(question)\n\nWorktree \(files.branch) · \(doc.path):\(range.lowerBound)-\(range.upperBound)\n" +
            excerpt.components(separatedBy: "\n").map { "> " + $0 }.joined(separator: "\n")
        Task {
            defer { sending = false }
            do {
                let now = try await model.fleet.worktreeFiles(key, files.query(.read, doc.path))
                guard now.document?.revision == doc.revision else {
                    problem = "Source changed. Reopen the file and select the current lines."
                    return
                }
                if newChat {
                    let name = agents.first { $0.id == agent }?.name ?? agent
                    let request = NewChatRequest(agent: agent, prompt: prompt, start: model.startChoice(for: name).start)
                    let created = try await model.fleet.call(key.device) { client, token in
                        try await client.startChat(request, workspace: key.workspace, bearer: token)
                    }
                    guard created.prompted else {
                        pane = created.pane ?? ""
                        newChat = false
                        problem = "Chat created. Check it before retrying the message."
                        return
                    }
                } else {
                    let destination = pane
                    guard chats.contains(where: { $0.chat.pane == destination }) else { throw FileIssue.moved }
                    if let issue = try await model.fleet.call(key.device, { client, token in
                        try await client.command(.prompt(text: prompt), pane: destination, bearer: token)
                    }) {
                        problem = issue
                        return
                    }
                }
                dismiss()
            } catch { problem = error.localizedDescription }
        }
    }
}
