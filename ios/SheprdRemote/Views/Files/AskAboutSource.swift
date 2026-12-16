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
    @State private var recipient: PromptDestination?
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
                    Picker("Chat", selection: $recipient) {
                        Text("Choose a chat").tag(nil as PromptDestination?)
                        ForEach(chats) { Text($0.chat.title).tag(Optional($0.promptDestination)) }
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
                                  (newChat ? agent.isEmpty : !chats.contains { $0.promptDestination == recipient }))
                }
            }
            .task {
                if chats.count == 1 { recipient = chats.first?.promptDestination }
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
        let destination = newChat ? nil : recipient
        Task {
            defer { sending = false }
            do {
                if let destination {
                    _ = try model.fleet.validateRecipient(destination)
                } else if !newChat { throw FileIssue.moved }
                let now = try await model.fleet.worktreeFiles(key, files.query(.read, doc.path))
                guard now.document?.revision == doc.revision else {
                    problem = "Source changed. Reopen the file and select the current lines."
                    return
                }
                if newChat {
                    let name = agents.first { $0.id == agent }?.name ?? agent
                    let request = NewChatRequest(
                        agent: agent,
                        prompt: prompt,
                        start: model.startChoice(for: name).start,
                        origin: .phoneApp(shortcuts: model.shortcuts.hints)
                    )
                    let created = try await model.fleet.call(key.device) { client, token in
                        try await client.startChat(request, workspace: key.workspace, bearer: token)
                    }
                    guard created.prompted else {
                        recipient = nil
                        newChat = false
                        problem = "Chat created. Check it before retrying the message."
                        return
                    }
                } else if let destination {
                    if let issue = try await model.fleet.sendPrivatePrompt(prompt, to: destination) {
                        problem = issue
                        return
                    }
                }
                dismiss()
            } catch { problem = error.localizedDescription }
        }
    }
}
