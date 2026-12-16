import SheprdRemoteCore
import SwiftUI

struct AutomationEditor: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let device, host: String
    let inventory: AutomationInventory
    let repo: String?
    let script: AutomationScript?
    var seed: AutomationDraft?
    @State private var draft = AutomationDraft(repo: "", name: "")
    @State private var preview: AutomationAnswer?
    @State private var checked: AutomationDraft?
    @State private var agreed = false
    @State private var progress: String?
    @State private var issue: String?
    @State private var saved: String?
    @State private var authors: [AgentChoice] = []
    @State private var author = ""
    @State private var space = ""
    @State private var asking = false
    @State private var chat: String?
    @State private var custom = false
    @State private var code = ""
    @State private var initialized = false

    private var online: Bool {
        model.fleet.machines.first(where: { $0.id == device }).map { Fleet.isOnline($0.status) && !$0.stale } ?? false
    }

    var body: some View {
        Form {
            if let saved {
                Section("Waiting for desktop approval") {
                    Text(saved)
                    Button("Done") { dismiss() }
                }
            } else {
                if let progress { ProgressView(progress) }
                if let issue { Text(issue).foregroundStyle(Tokens.StatusInk.blocked) }
                if !online { Label("Offline · Draft kept here", systemImage: "wifi.slash") }
                if let preview, let checked {
                    review(preview, checked)
                } else {
                    Group {
                        if let watch = draft.binding?.watch {
                            WatchOptions(inventory: inventory, draft: $draft, watch: Binding(
                                get: { draft.binding?.watch ?? watch }, set: { draft.binding?.watch = $0 }))
                        } else {
                            Section(host) {
                                Picker("Repository", selection: $draft.repo) {
                                    ForEach(inventory.repos, id: \.self) { Text($0).tag($0) }
                                }.disabled(script != nil).onChange(of: draft.repo) { old, _ in
                                    if !old.isEmpty { draft.binding = nil; space = "" }
                                }
                                TextField("Filename without .luau", text: $draft.name)
                                    .autocorrectionDisabled().textInputAutocapitalization(.never).disabled(script != nil)
                            }
                            authoring
                            if script == nil || script?.form != nil { Toggle("Use Luau source", isOn: $custom) }
                            if custom {
                                Section("Luau · Edit the trigger and time zone here") {
                                    TextEditor(text: $code).font(.body.monospaced()).frame(minHeight: 240)
                                        .autocorrectionDisabled().textInputAutocapitalization(.never)
                                    Text("For at and cron use tz = \"Europe/Paris\" or omit tz for host time. Keep every existing action you want to retain.").font(.caption)
                                }
                            } else { schedule }
                        }
                        Button("Check and review plan") {
                            var copy = draft
                            copy.source = custom ? code : nil
                            if custom { copy.binding = nil }
                            send(copy, token: nil)
                        }.disabled(!online || draft.binding?.watch?.selected == false || draft.name.isEmpty || (custom ? code.isEmpty : draft.task.isEmpty))
                    }.disabled(progress != nil)
                }
            }
        }
        .navigationTitle(preview != nil ? "Review plan" : draft.binding?.watch != nil ? "Watch for changes" : script == nil ? "New automation" : "Edit automation")
        .navigationBarTitleDisplayMode(.inline)
        .task {
            guard !initialized else { return }
            initialized = true
            let project = script?.repo ?? repo.flatMap { inventory.repos.contains($0) ? $0 : nil } ?? inventory.repos.first ?? ""
            draft = seed ?? script?.form ?? AutomationDraft(repo: project, name: script?.name ?? "", base: script?.hash)
            if let source = script?.source { custom = script?.form == nil; code = source }
            guard draft.binding?.watch == nil else { return }
            authors = (try? await model.fleet.newOptions(device).agents) ?? []
        }
        .confirmationDialog("Start a chat with \(author) on \(host)? This sends your description and can spend tokens.", isPresented: $asking, titleVisibility: .visible) {
            Button("Send description") { ask() }
        }
    }

    @ViewBuilder private var authoring: some View {
        Section("Describe the task") {
            TextField("Review documentation changes every weekday…", text: $draft.task, axis: .vertical)
                .lineLimit(3...10)
            if let chat {
                // This editor is a view destination. A value push would remove it.
                NavigationLink {
                    Route.chat(PaneKey(device: device, pane: chat), title: "Draft automation")
                        .screen.makesRoomForConnectionToast().offStackPath()
                } label: {
                    Label("Open drafting chat", systemImage: "bubble.left")
                }
                Text("Copy the Luau reply back here and review it. No agent can approve a script.").font(.caption)
            } else if !authors.isEmpty {
                DisclosureGroup("Draft with an agent") {
                    Picker("Author", selection: $author) {
                        Text("Choose an agent").tag("")
                        ForEach(authors) { Text($0.name).tag($0.id) }
                    }
                    Picker("Workspace", selection: $space) {
                        Text("Select one").tag("")
                        ForEach(inventory.targets.filter { $0.repo == draft.repo }) { Text($0.label).tag($0.workspace) }
                    }
                    Text("Starts a chat in this workspace. Only the description is sent. Copy its Luau reply into the source field.").font(.footnote)
                    Button("Ask for a draft") { asking = true }
                        .disabled(!online || draft.task.isEmpty || author.isEmpty || !inventory.targets.contains { $0.repo == draft.repo && $0.workspace == space })
                }
            }
        }
    }

    @ViewBuilder private var schedule: some View {
        Section("Action") {
            Picker("Run on the computer", selection: Binding(get: { draft.agent }, set: { agent in
                guard agent != draft.agent else { return }
                draft.agent = agent
                draft.binding = nil
            })) {
                Text("Notify with this text").tag("notify")
                Text("Claude chat").tag("claude")
                Text("Codex chat").tag("codex")
            }
            if draft.agent != "notify" && ["every", "at", "cron", "manual"].contains(draft.kind) {
                AutomationDestination(inventory: inventory, draft: $draft)
            }
            if draft.agent != "notify" && draft.binding == nil {
                Toggle("Reuse this script’s chat", isOn: $draft.reuse)
                Text("Runs per open workspace. Busy reused chats queue the prompt. Limit of one agent per run.").font(.caption)
            }
        }
        Section("Trigger") {
            Picker("When", selection: Binding(get: { draft.kind }, set: { kind in
                guard draft.kind != kind else { return }
                if ["pr", "commit", "push"].contains(kind) { draft.binding = nil }
                draft.kind = kind
                draft.value = AutomationDraft.initial(kind)
            })) {
                ForEach(AutomationDraft.triggers, id: \.self) { Text($0.capitalized).tag($0) }
            }
            if draft.kind == "pr" {
                Picker("PR event", selection: $draft.value) {
                    ForEach(AutomationDraft.events, id: \.self) { Text($0).tag($0) }
                }
                Text("Notifications for non-fork PRs with an agent, once per head commit.").font(.caption)
            } else if draft.kind != "manual" {
                let label = ["at": "Time (HH:mm)", "every": "Interval (1m–30d)", "cron": "Five-field cron"][draft.kind] ?? "Debounce (10s–1h)"
                LabeledContent(label) { TextField(label, text: $draft.value).multilineTextAlignment(.trailing) }
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                if draft.kind == "at" { TextField("Days", text: $draft.days).textInputAutocapitalization(.never) }
                if draft.kind == "at" || draft.kind == "cron" {
                    TextField("Host time zone or enter Europe/Paris", text: $draft.zone).autocorrectionDisabled().textInputAutocapitalization(.never)
                }
            }
        }
    }

    @ViewBuilder private func review(_ answer: AutomationAnswer, _ copy: AutomationDraft) -> some View {
        Section(host) {
            Text("\(copy.repo)/.herdr/automations/\(copy.name).luau")
            if copy.base != nil { Text("Replacing this script suspends its schedule until approved again.") }
            Text("The computer will require a separate approval. Saving does not start a run.")
        }
        Section("Complete plan") {
            Text(verbatim: answer.plan ?? "").font(.caption.monospaced()).textSelection(.enabled)
            Text(verbatim: answer.hash ?? "").font(.caption2.monospaced()).textSelection(.enabled)
            DisclosureGroup("Exact Luau") { Text(verbatim: answer.source ?? "").font(.caption.monospaced()).textSelection(.enabled) }
        }
        Section {
            Toggle("I reviewed the scope, steps and limits", isOn: $agreed)
            Button("Save for desktop approval") { send(copy, token: answer.reviewed) }
                .disabled(!online || !agreed || answer.reviewed == nil || answer.plan == nil)
            Button("Revise draft") { preview = nil; agreed = false }
        }.disabled(progress != nil)
    }

    private func send(_ copy: AutomationDraft, token: String?) {
        guard progress == nil else { return }
        issue = nil
        progress = token == nil ? "Checking every path…" : "Saving on \(host)…"
        let intent = AutomationIntent(request: AutomationRequest(action: token == nil ? "check" : "save", draft: copy, reviewed: token))
        Task {
            defer { progress = nil }
            do {
                let answer = try await model.fleet.automationAction(device, intent)
                if token != nil { saved = answer.message ?? "Check the script on \(host)." }
                else { checked = copy; preview = answer; agreed = false }
            } catch {
                issue = error.localizedDescription
                if token != nil { agreed = false; issue = "Check the file before retrying. \(error.localizedDescription)" }
            }
        }
    }

    private func ask() {
        guard progress == nil else { return }
        progress = "Starting drafting chat…"
        let request = NewChatRequest(
            agent: author,
            prompt: draft.authorPrompt,
            origin: .phoneApp(shortcuts: model.shortcuts.hints)
        )
        let workspace = space
        Task {
            defer { progress = nil }
            do {
                let made = try await model.fleet.call(device) { client, token in
                    try await client.startChat(request, workspace: workspace, bearer: token)
                }
                chat = made.pane
                custom = true
                if chat == nil { issue = "Check Home for the new chat before sending another request." }
            } catch { issue = error.localizedDescription }
        }
    }
}
