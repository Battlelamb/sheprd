import SheprdRemoteCore
import SwiftUI

/// WhatsApp-style iOS Share Sheet form: prominent screenshot preview at the top,
/// quick Host / Project / Provider / LLM / Thinking / Mode / Branch selectors,
/// and a pinned bottom prompt composer bar with an accent Send button.
struct ShareView: View {
    @Bindable var model: ShareModel
    @FocusState private var promptFocused: Bool
    @State private var previewedPicture: SharedPicture?

    var body: some View {
        NavigationStack {
            Form {
                if !model.unlocked {
                    Section { ProgressView().frame(maxWidth: .infinity) }
                } else {
                    if !model.pictures.isEmpty {
                        screenshotSection
                    }
                    Section {
                        Picker("Destination", selection: $model.destination.animation()) {
                            ForEach(ShareDestination.allCases, id: \.self) { destination in
                                Text(destination.title).tag(destination)
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                    }
                    if model.destination == .worktree {
                        worktreeSections
                    } else {
                        existingChatSection
                    }
                    if let problem = model.problem {
                        Section {
                            Text(problem).foregroundStyle(.red).font(.footnote)
                        }
                    }
                }
            }
            .disabled(model.sending)
            .task(id: model.project) { await model.loadBases() }
            .safeAreaInset(edge: .bottom) {
                if model.unlocked {
                    composerBar
                }
            }
            .navigationTitle("Send to Sheprd")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { model.cancel() }
                        .disabled(model.sending)
                }
            }
            .sheet(item: $previewedPicture) { item in
                NavigationStack {
                    Image(uiImage: item.image)
                        .resizable()
                        .scaledToFit()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(Color(.systemBackground))
                        .navigationTitle("Screenshot")
                        .navigationBarTitleDisplayMode(.inline)
                        .toolbar {
                            ToolbarItem(placement: .confirmationAction) {
                                Button("Done") { previewedPicture = nil }
                            }
                        }
                }
            }
        }
    }

    private var screenshotSection: some View {
        Section {
            if model.pictures.count == 1, let item = model.pictures.first {
                screenshotTile(item, maxWidth: nil, maxHeight: 280)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(.vertical, 2)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 10) {
                        ForEach(model.pictures) { item in
                            screenshotTile(item, maxWidth: 260, maxHeight: 168)
                        }
                    }
                    .padding(.vertical, 2)
                }
            }
        } header: {
            Text(model.pictures.count == 1 ? "Screenshot" : "\(model.pictures.count) Screenshots")
        }
    }

    private func screenshotTile(_ item: SharedPicture, maxWidth: CGFloat?, maxHeight: CGFloat) -> some View {
        ZStack(alignment: .topTrailing) {
            Image(uiImage: item.image)
                .resizable()
                .scaledToFit()
                .frame(maxWidth: maxWidth, maxHeight: maxHeight)
                .clipShape(.rect(cornerRadius: 12))
                .overlay(
                    RoundedRectangle(cornerRadius: 12)
                        .strokeBorder(.separator, lineWidth: 0.5)
                )
                .contentShape(.rect(cornerRadius: 12))
                .onTapGesture {
                    previewedPicture = item
                }
            Button {
                model.removePicture(item.id)
            } label: {
                Image(systemName: "xmark.circle.fill")
                    .font(.title3)
                    .symbolRenderingMode(.palette)
                    .foregroundStyle(.white, .black.opacity(0.65))
            }
            .buttonStyle(.plain)
            .padding(6)
            .accessibilityLabel("Remove screenshot")
        }
    }

    @ViewBuilder
    private var worktreeSections: some View {
        if model.computers.isEmpty {
            Section {
                Text("Pair a computer in Sheprd first so its projects and agents appear here.")
                    .foregroundStyle(.secondary)
            }
        } else {
            Section("Host & Worktree") {
                Picker("Host", selection: Binding(
                    get: { model.selectedComputerId },
                    set: { model.selectComputer($0) }
                )) {
                    ForEach(model.computers, id: \.fingerprint.hex) { computer in
                        Text(computer.name).tag(computer.fingerprint.hex)
                    }
                }

                Picker("Worktree Mode", selection: Binding(
                    get: { model.worktreeMode },
                    set: { mode in
                        withAnimation { model.selectWorktreeMode(mode) }
                    }
                )) {
                    ForEach(ShareWorktreeMode.allCases, id: \.self) { mode in
                        Text(mode.title).tag(mode)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()

                switch model.worktreeMode {
                case .createNew:
                    if let backend = model.backend, let options = model.currentOptions {
                        Picker("Backend", selection: Binding(
                            get: { backend }, set: { model.preferredBackend = $0.rawValue }
                        )) {
                            ForEach(options.offeredBackends, id: \.self) { choice in
                                Text(choice.label).tag(choice)
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        if let hint = backend.availabilityHint {
                            Text(hint).font(.footnote).foregroundStyle(.secondary)
                        }
                        if !model.terminals.isEmpty {
                            Picker("Open in", selection: Binding(
                                get: { model.terminal },
                                set: {
                                    model.preferredBackend = backend.rawValue
                                    model.selectedTerminal = $0
                                }
                            )) {
                                Text("Chat").tag(String?.none)
                                ForEach(model.terminals, id: \.self) { id in
                                    Text("Terminal · \(options.agents.first { $0.id == id }?.name ?? id)").tag(Optional(id))
                                }
                            }
                        }
                    } else if model.currentOptions != nil {
                        LabeledContent("Backend", value: "Automatic")
                        Text("Update Sheprd on this computer to choose a backend.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    if let options = model.currentOptions, !options.folders.isEmpty {
                        NavigationLink {
                            ShareProjectPicker(options: options, selection: Binding(
                                get: { model.selectedProjectPath },
                                set: { model.selectProject($0) }
                            ))
                        } label: {
                            HStack {
                                Text("Project")
                                Spacer()
                                VStack(alignment: .trailing, spacing: 2) {
                                    Text(folderTitle(model.effectiveProjectPath))
                                        .foregroundStyle(model.effectiveProjectPath.isEmpty ? .secondary : .primary)
                                    if !model.effectiveProjectPath.isEmpty {
                                        Text(model.effectiveProjectPath)
                                            .font(.caption2.monospaced())
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                            .truncationMode(.head)
                                    }
                                }
                            }
                        }
                    } else if model.loadingOptions {
                        HStack {
                            Text("Loading projects & agents…")
                                .foregroundStyle(.secondary)
                            Spacer()
                            ProgressView()
                        }
                    } else {
                        TextField("Project folder path", text: $model.customProjectPath)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .font(.body.monospaced())
                    }
                case .chooseExisting:
                    if !model.currentWorkspaces.isEmpty {
                        NavigationLink {
                            ShareWorktreePicker(
                                workspaces: model.currentWorkspaces,
                                selection: Binding(
                                    get: { model.selectedWorkspaceId },
                                    set: { model.selectWorkspace($0) }
                                )
                            )
                        } label: {
                            HStack {
                                Text("Worktree")
                                Spacer()
                                if let ws = model.selectedWorkspace {
                                    VStack(alignment: .trailing, spacing: 2) {
                                        HStack(spacing: 6) {
                                            if let pr = ws.prNumber {
                                                SharePullRequestPill(number: pr, tone: ws.prTone)
                                            }
                                            Text(ws.label)
                                                .foregroundStyle(.primary)
                                                .lineLimit(1)
                                        }
                                        if let subtitle = worktreeSubtitle(ws) {
                                            Text(subtitle)
                                                .font(.caption2.monospaced())
                                                .foregroundStyle(.secondary)
                                                .lineLimit(1)
                                                .truncationMode(.middle)
                                        }
                                    }
                                } else {
                                    Text("Choose")
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                    } else if model.loadingWorkspaces {
                        HStack {
                            Text("Loading worktrees…")
                                .foregroundStyle(.secondary)
                            Spacer()
                            ProgressView()
                        }
                    } else {
                        Text("No open worktrees found on this host yet.")
                            .foregroundStyle(.secondary)
                    }
                }
            }

            if model.usesProvider { providerSection }

            if model.worktreeMode == .createNew {
                Section("New Worktree") {
                    if let base = model.base {
                        Picker("Base", selection: Binding(
                            get: { base }, set: { model.selectedBase = $0 }
                        )) {
                            ForEach(model.bases, id: \.self) { Text($0.label).tag($0) }
                        }
                        .pickerStyle(.navigationLink)
                    }
                    HStack {
                        Text("Branch")
                            .foregroundStyle(.secondary)
                        TextField("worktree/fix", text: $model.branch)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .font(.body.monospaced())
                            .multilineTextAlignment(.trailing)
                    }
                    TextField("Title (optional)", text: $model.title)
                }
            }
        }
    }

    private var providerSection: some View {
        Section("Provider & LLM") {
            if model.agents.isEmpty {
                TextField("Agent (e.g. claude, codex)", text: $model.selectedAgentId)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            } else {
                Picker("Provider", selection: Binding(
                    get: { model.selectedAgentId },
                    set: { model.selectAgent($0) }
                )) {
                    ForEach(model.agents) { agent in
                        Text(agent.name).tag(agent.id)
                    }
                }
            }

            if let agent = model.selectedAgent, !agent.models.isEmpty {
                Picker("LLM", selection: Binding(
                    get: { model.selectedModelId },
                    set: { model.selectModel($0) }
                )) {
                    Text("Agent Default").tag("")
                    ForEach(agent.models) { choice in
                        Text(choice.name).tag(choice.id)
                    }
                }
            }

            if let agent = model.selectedAgent, !agent.thoughtLevels.isEmpty {
                Picker("Thinking", selection: Binding(
                    get: { model.selectedThoughtId },
                    set: { model.selectThought($0) }
                )) {
                    Text("Default").tag("")
                    ForEach(agent.thoughtLevels) { choice in
                        Text(choice.name).tag(choice.id)
                    }
                }
            }

            if let agent = model.selectedAgent, !agent.modes.isEmpty {
                Picker("Mode", selection: Binding(
                    get: { model.selectedModeId },
                    set: { model.selectMode($0) }
                )) {
                    Text("Agent Default").tag("")
                    ForEach(agent.modes) { choice in
                        Text(choice.name).tag(choice.id)
                    }
                }
            }

            Toggle("Auto-accept tool calls", isOn: $model.autoAccept)
        }
    }

    private var existingChatSection: some View {
        Section("Chat") {
            if model.chats.isEmpty {
                Text("Open Sheprd once with a computer connected so its chats are listed here.")
                    .foregroundStyle(.secondary)
            } else {
                Picker("Chat", selection: $model.chat) {
                    ForEach(model.chats) { chat in
                        VStack(alignment: .leading) {
                            Text(chat.title)
                            Text("\(chat.computer) · \(chat.workspace)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .tag(Optional(chat))
                    }
                }
                .pickerStyle(.navigationLink)
            }
        }
    }

    private var composerBar: some View {
        VStack(spacing: 6) {
            if let status = model.statusText, model.sending {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(status).font(.caption).foregroundStyle(.secondary)
                    Spacer()
                }
                .padding(.horizontal, 16)
                .padding(.top, 6)
            }
            HStack(alignment: .bottom, spacing: 10) {
                TextField(
                    "What should the agent fix?",
                    text: $model.text,
                    axis: .vertical
                )
                .lineLimit(1...5)
                .focused($promptFocused)
                .disabled(model.sending)
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(.secondary.opacity(0.12), in: RoundedRectangle(cornerRadius: 20, style: .continuous))

                Button {
                    model.send()
                } label: {
                    Group {
                        if model.sending {
                            ProgressView()
                                .tint(.white)
                        } else {
                            Image(systemName: "arrow.up")
                                .font(.system(size: 16, weight: .bold))
                                .foregroundStyle(.white)
                        }
                    }
                    .frame(width: 36, height: 36)
                    .background(model.canSend ? Color.accentColor : Color.secondary.opacity(0.4), in: Circle())
                }
                .disabled(!model.canSend)
                .accessibilityLabel(sendButtonLabel)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
        }
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }

    private var sendButtonLabel: String {
        switch model.destination {
        case .worktree:
            model.worktreeMode == .createNew ? "Create worktree and start agent" : "Start agent in worktree"
        case .existingChat:
            "Send to chat"
        }
    }

    private func folderTitle(_ path: String) -> String {
        guard !path.isEmpty else { return "Choose" }
        return URL(filePath: path).lastPathComponent
    }

    private func worktreeSubtitle(_ ws: ShareOptionsCache.CachedWorkspace) -> String? {
        let parts = [ws.repoLabel, ws.branch].compactMap { $0 }.filter { !$0.isEmpty }
        if !parts.isEmpty {
            return parts.joined(separator: " · ")
        }
        return ws.cwd.isEmpty ? nil : ws.cwd
    }
}

private struct ShareProjectPicker: View {
    let options: NewOptions
    @Binding var selection: String
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    private var filteredRecent: [String] {
        filter(options.recent)
    }

    private var filteredRoots: [NewOptions.Root] {
        options.roots.compactMap { root in
            let matches = filter(root.folders)
            return matches.isEmpty ? nil : NewOptions.Root(path: root.path, folders: matches)
        }
    }

    private var trimmedQuery: String {
        query.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var offersCustomPath: Bool {
        (trimmedQuery.hasPrefix("/") || trimmedQuery.hasPrefix("~/"))
            && !options.folders.contains(trimmedQuery)
    }

    var body: some View {
        List {
            if offersCustomPath {
                Section("Custom Path") {
                    row(trimmedQuery)
                }
            }
            if !filteredRecent.isEmpty {
                Section("Recent") {
                    ForEach(filteredRecent, id: \.self) { row($0) }
                }
            }
            ForEach(filteredRoots) { root in
                Section(URL(filePath: root.path).lastPathComponent) {
                    ForEach(root.folders, id: \.self) { row($0) }
                }
            }
        }
        .searchable(text: $query, prompt: "Filter or type /path/to/repo")
        .navigationTitle("Project")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func row(_ path: String) -> some View {
        Button {
            selection = path
            dismiss()
        } label: {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(URL(filePath: path).lastPathComponent)
                        .foregroundStyle(Color(.label))
                    Text(path)
                        .font(.caption.monospaced())
                        .foregroundStyle(Color(.secondaryLabel))
                        .lineLimit(1)
                        .truncationMode(.head)
                }
                Spacer()
                if selection == path {
                    Image(systemName: "checkmark")
                        .foregroundStyle(Color.accentColor)
                }
            }
        }
    }

    private func filter(_ paths: [String]) -> [String] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return paths }
        return paths.filter { $0.localizedCaseInsensitiveContains(trimmed) }
    }
}

private struct SharePullRequestPill: View {
    let number: UInt64
    let tone: Home.PullRequest.Tone?

    private var tint: Color {
        switch tone {
        case .merged: .purple
        case .ready: .green
        case .attention: .red
        case .queued, .waiting: .orange
        case .held: .yellow
        case .other, nil: .secondary
        }
    }

    var body: some View {
        Text(verbatim: "#\(number)")
            .font(.caption2.monospaced().weight(.semibold))
            .foregroundStyle(tint)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(tint.opacity(0.14), in: Capsule())
    }
}

struct ShareWorktreePicker: View {
    let workspaces: [ShareOptionsCache.CachedWorkspace]
    @Binding var selection: String
    @Environment(\.dismiss) private var dismiss
    @State private var query: String

    init(
        workspaces: [ShareOptionsCache.CachedWorkspace],
        selection: Binding<String>,
        initialQuery: String = ""
    ) {
        self.workspaces = workspaces
        _selection = selection
        _query = State(initialValue: initialQuery)
    }

    private var filtered: [ShareOptionsCache.CachedWorkspace] {
        workspaces.filter { $0.matches(query: query) }
    }

    var body: some View {
        List {
            if filtered.isEmpty {
                Text("No matching worktrees or PRs.")
                    .foregroundStyle(.secondary)
            } else {
                ForEach(filtered) { ws in
                    Button {
                        selection = ws.id
                        dismiss()
                    } label: {
                        HStack(alignment: .center, spacing: 10) {
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(ws.label)
                                        .foregroundStyle(Color(.label))
                                        .lineLimit(1)
                                    if let pr = ws.prNumber {
                                        SharePullRequestPill(number: pr, tone: ws.prTone)
                                    }
                                }
                                let meta = [ws.repoLabel, ws.branch]
                                    .compactMap { $0 }
                                    .filter { !$0.isEmpty }
                                    .joined(separator: " · ")
                                if !meta.isEmpty {
                                    Text(meta)
                                        .font(.caption.monospaced())
                                        .foregroundStyle(Color(.secondaryLabel))
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                }
                                if !ws.cwd.isEmpty {
                                    Text(ws.cwd)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(Color(.tertiaryLabel))
                                        .lineLimit(1)
                                        .truncationMode(.head)
                                }
                            }
                            Spacer(minLength: 4)
                            if selection == ws.id {
                                Image(systemName: "checkmark")
                                    .foregroundStyle(Color.accentColor)
                            }
                        }
                    }
                }
            }
        }
        .searchable(text: $query, prompt: "Search worktrees, branches, or PR #")
        .navigationTitle("Worktree")
        .navigationBarTitleDisplayMode(.inline)
    }
}
