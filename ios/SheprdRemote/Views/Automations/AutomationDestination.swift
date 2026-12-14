import SwiftUI

struct AutomationDestination: View {
    let inventory: AutomationInventory
    @Binding var draft: AutomationDraft

    private var targets: [AutomationInventory.Target] {
        inventory.targets.filter { $0.repo == draft.repo && $0.branch != nil }
    }

    var body: some View {
        Picker("Run in", selection: Binding(get: { draft.binding?.workspace ?? "" }, set: { selected in
            draft.binding = targets.first { $0.workspace == selected }?.destination()
            draft.reuse = false
        })) {
            Text("Each open workspace").tag("")
            ForEach(targets) { Text("\($0.label) · \($0.cwd)").tag($0.workspace) }
        }
        if let binding = draft.binding {
            let target = targets.first { $0.workspace == binding.workspace && $0.cwd == binding.cwd && $0.branch == binding.branch }
            let chats = (target?.chats ?? []).filter { $0.agent == draft.agent }
            Picker("Conversation", selection: Binding(get: { binding.chat ?? "" }, set: { choice in
                draft.binding?.chat = choice.isEmpty ? nil : choice
            })) {
                Text("New chat each run").tag("")
                ForEach(chats) { Text("Continue · \($0.description)").tag($0.id) }
            }
            if target == nil || (binding.chat != nil && !chats.contains { $0.id == binding.chat }) {
                Text("Destination unavailable. Choose again.").foregroundStyle(Tokens.StatusInk.blocked)
            }
            Text("Runs pause if this workspace, branch or conversation changes. An existing chat keeps its model, context and permissions. Busy chats queue scheduled prompts.").font(.caption)
        }
    }
}

struct WatchOptions: View {
    let inventory: AutomationInventory
    @Binding var draft: AutomationDraft
    @Binding var watch: AutomationWatch
    var body: some View {
        Section("github.com/\(watch.slug) #\(watch.number)") {
            if let binding = draft.binding {
                Text("\(binding.cwd) · \(binding.branch)")
                if let chat = inventory.targets.flatMap({ $0.chats ?? [] }).first(where: { $0.id == binding.chat }) {
                    Text("\(chat.agent) · \(chat.description)")
                }
            }
            Text("The computer checks GitHub every minute after desktop approval. It follows new commits and stops on merge or close.")
        }
        Section("Wake this chat for") {
            Toggle("First failure or all checks passed", isOn: $watch.checks)
            Toggle("New reviews by others", isOn: $watch.reviews)
            Toggle("Merge conflicts", isOn: $watch.conflicts)
            Toggle("PR was merged", isOn: $watch.merged)
        }
        Section("Message after the PR number, revision and status") {
            Text(draft.task)
            Text("One message when idle. Uses tokens and existing chat permissions. No logs or review text are sent.").font(.footnote)
        }
    }
}
