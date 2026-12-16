import SheprdRemoteCore
import SwiftUI

/// A chat for something that belongs to no project: a workspace of its own
/// on the computer's home folder, with an agent and an optional first
/// prompt, opened once it is made.
struct LooseChatSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let device: String
    @State private var options: NewOptions?
    @State private var agent = ""
    @State private var title = ""
    @State private var prompt = ""
    @State private var problem: String?
    @State private var working = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Title (optional)", text: $title)
                } footer: {
                    if let home = options?.home {
                        Text("Starts in \(home) on \(computerName), outside any project.")
                    } else if options != nil {
                        Text("\(computerName) runs an older Sheprd that cannot start a chat outside a project. Update it from the computer’s page in Settings.")
                    }
                }
                Section("Agent") {
                    if let options {
                        AgentGrid(agents: options.agents, selection: $agent)
                        if let name = options.agents.first(where: { $0.id == agent })?.name {
                            StartChoiceRow(agent: name)
                        }
                    } else if problem == nil {
                        ProgressView("Loading agents…")
                    }
                }
                Section {
                    FirstPromptField(prompt: $prompt)
                } header: {
                    Text("First prompt")
                } footer: {
                    if let problem { Text(problem).foregroundStyle(.red) }
                }
                if options == nil, problem != nil {
                    Button("Retry") { Task { await load() } }
                }
            }
            .followsFirstPrompt(prompt)
            .disabled(working)
            .navigationTitle("New Chat")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() }.disabled(working) }
                ToolbarItem(placement: .confirmationAction) {
                    if working {
                        ProgressView()
                    } else {
                        Button("Start") { start() }.disabled(chosen == nil || options?.home == nil)
                    }
                }
            }
            .task { if options == nil { await load() } }
        }
        .interactiveDismissDisabled(working)
    }

    private var computerName: String {
        model.fleet.machines.first { $0.id == device }.map { model.displayName($0.computer) } ?? "This computer"
    }

    private var chosen: AgentChoice? {
        options?.agents.first { $0.id == agent }
    }

    private func load() async {
        problem = nil
        do {
            let loaded = try await model.fleet.newOptions(device)
            agent = loaded.agent(preferring: [model.recentAgent, "claude"])?.id ?? ""
            options = loaded
        } catch where !Task.isCancelled { problem = error.localizedDescription } catch {}
    }

    private func start() {
        guard !working, let home = options?.home, let choice = chosen else { return }
        let request = NewWorkspaceRequest(
            cwd: home, agent: choice.id,
            prompt: prompt.trimmingCharacters(in: .whitespacesAndNewlines),
            start: model.startChoice(for: choice.name).start,
            title: NewWorkspaceRequest.looseTitle(title, prompt: prompt),
            separate: true,
            origin: .phoneApp(shortcuts: model.shortcuts.hints)
        )
        working = true
        problem = nil
        Task {
            defer { working = false }
            do {
                let created = try await model.fleet.call(device) { client, token in try await client.createWorkspace(request, bearer: token) }
                model.recentAgent = choice.id
                dismiss()
                model.opened(created, prompt: request.prompt, start: request.start, device: device, title: choice.name)
            } catch {
                problem = error.localizedDescription
            }
        }
    }
}
