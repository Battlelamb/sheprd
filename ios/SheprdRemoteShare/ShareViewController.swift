import LocalAuthentication
import SheprdRemoteCore
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// WhatsApp-style Share Sheet extension for Sheprd: attach screenshots, links,
/// or text, choose Host (computer), Project, Provider (ACP agent), LLM (model),
/// Thinking/Mode, and a prompt to spin up a new Git worktree + ACP agent — or
/// send straight into an existing chat.
final class ShareViewController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        let model = ShareModel(items: extensionContext?.inputItems as? [NSExtensionItem] ?? []) { [weak self] sent in
            if sent {
                self?.extensionContext?.completeRequest(returningItems: nil)
            } else {
                self?.extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
            }
        }
        let host = UIHostingController(rootView: ShareView(model: model))
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
        Task {
            guard await model.unlock() else { return }
            await model.load()
        }
    }
}

enum ShareDestination: String, CaseIterable, Hashable {
    case worktree
    case existingChat

    var title: String {
        switch self {
        case .worktree: "Worktree"
        case .existingChat: "Existing Chat"
        }
    }
}

enum ShareWorktreeMode: String, CaseIterable, Hashable {
    case createNew = "new"
    case chooseExisting = "existing"

    var title: String {
        switch self {
        case .createNew: "Create New"
        case .chooseExisting: "Choose Existing"
        }
    }
}

struct SharedPicture: Identifiable {
    let id = UUID()
    let image: UIImage
}

@MainActor
@Observable
final class ShareModel {
    var destination: ShareDestination = .worktree
    var worktreeMode: ShareWorktreeMode = .createNew
    var text = ""
    var pictures: [SharedPicture] = []

    // Paired computers & cached/live options (Worktree)
    private(set) var computers: [Computer] = []
    var selectedComputerId: String = ""
    var optionsByComputer: [String: NewOptions] = [:]
    var workspacesByComputer: [String: [ShareOptionsCache.CachedWorkspace]] = [:]
    var loadingOptions = false
    var loadingWorkspaces = false
    var selectedProjectPath: String = ""
    var customProjectPath: String = ""
    var selectedWorkspaceId: String = ""
    private let proposal = NewWorkspaceRequest.proposedBranch()
    private var editedBranch: String?
    var branch: String {
        get { editedBranch ?? NewWorkspaceRequest.branch(title: title, proposal: proposal) }
        set { editedBranch = NewWorkspaceRequest.branchText(newValue) }
    }
    private var recent: RecentWorkspace.Made?
    var preferredBackend: String?
    var backend: WorktreeBackend? {
        currentOptions?.backend(preferring: preferredBackend ?? recent?.workspace.backend)
    }

    var selectedTerminal: String?
    var terminals: [String] {
        guard !loadingSharedItems else { return [] }
        return currentOptions?.shareTerminals(backend: backend, hasPictures: !pictures.isEmpty) ?? []
    }
    var terminal: String? { selectedTerminal.flatMap { terminals.contains($0) ? $0 : nil } }
    var usesProvider: Bool { worktreeMode != .createNew || (backend != .t3 && terminal == nil) }

    struct Project: Equatable {
        let computer: String
        let path: String
    }
    var project: Project? {
        guard unlocked, destination == .worktree, worktreeMode == .createNew, !selectedComputerId.isEmpty,
              !effectiveProjectPath.isEmpty, currentOptions?.backends != nil else { return nil }
        return Project(computer: selectedComputerId, path: effectiveProjectPath)
    }
    private var loadedProject: Project?
    private var loadedBases: [NewSources.Base] = []
    var bases: [NewSources.Base] { loadedProject == project ? loadedBases : [] }
    var selectedBase: NewSources.Base?
    var base: NewSources.Base? { selectedBase.flatMap { bases.contains($0) ? $0 : nil } ?? bases.first }

    func loadBases() async {
        guard let project, project != loadedProject else { return }
        // Debounce typing in the custom path field.
        if currentOptions?.folders.contains(project.path) != true {
            try? await Task.sleep(for: .milliseconds(350))
        }
        guard !Task.isCancelled else { return }
        let sources = try? await BackgroundCommands.newSources(computer: project.computer, cwd: project.path)
        guard !Task.isCancelled, self.project == project else { return }
        selectedBase = nil
        loadedBases = sources?.bases ?? []
        loadedProject = project
    }

    var title: String = ""
    var selectedAgentId: String = "claude"
    var selectedModelId: String = ""
    var selectedThoughtId: String = ""
    var selectedModeId: String = ""
    var autoAccept: Bool = false

    // Existing chat fallback
    var chat: WidgetSummary.Chat?
    /// Empty until the owner is confirmed: chat titles, computers, and
    /// workspaces are what the app lock hides.
    private(set) var chats: [WidgetSummary.Chat] = []
    private(set) var unlocked = false
    var loadingSharedItems = false
    var problem: String?
    var statusText: String?
    var sending = false

    private let items: [NSExtensionItem]
    private let finish: (Bool) -> Void
    private var optionsTask: Task<Void, Never>?
    private var workspacesTask: Task<Void, Never>?
    private var userPickedModel = false
    private var userPickedThought = false
    private var userPickedMode = false

    init(items: [NSExtensionItem], finish: @escaping (Bool) -> Void) {
        self.items = items
        self.finish = finish
        self.loadingSharedItems = !items.isEmpty
    }

    #if DEBUG
    func seedForPreview(
        computers: [Computer],
        optionsByComputer: [String: NewOptions],
        workspacesByComputer: [String: [ShareOptionsCache.CachedWorkspace]],
        pictures: [SharedPicture]
    ) {
        self.computers = computers
        self.optionsByComputer = optionsByComputer
        self.workspacesByComputer = workspacesByComputer
        self.pictures = pictures
        self.unlocked = true
        self.loadingSharedItems = false
    }
    #endif

    var selectedComputer: Computer? {
        computers.first { $0.fingerprint.hex == selectedComputerId } ?? computers.first
    }

    var currentOptions: NewOptions? {
        guard let id = selectedComputer?.fingerprint.hex else { return nil }
        return optionsByComputer[id]
    }

    var currentWorkspaces: [ShareOptionsCache.CachedWorkspace] {
        guard let id = selectedComputer?.fingerprint.hex else { return [] }
        return workspacesByComputer[id] ?? []
    }

    var selectedWorkspace: ShareOptionsCache.CachedWorkspace? {
        currentWorkspaces.first { $0.id == selectedWorkspaceId }
    }

    var agents: [AgentChoice] {
        currentOptions?.agents ?? []
    }

    var selectedAgent: AgentChoice? {
        agents.first { $0.id == selectedAgentId } ?? agents.first
    }

    var effectiveProjectPath: String {
        let custom = customProjectPath.trimmingCharacters(in: .whitespacesAndNewlines)
        return custom.isEmpty ? selectedProjectPath : custom
    }

    var canSend: Bool {
        guard unlocked, !sending, !loadingSharedItems else { return false }
        let hasContent = !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !pictures.isEmpty
        guard hasContent else { return false }
        switch destination {
        case .worktree:
            guard selectedComputer != nil, !usesProvider || !selectedAgentId.isEmpty else { return false }
            switch worktreeMode {
            case .createNew:
                return currentOptions != nil && !effectiveProjectPath.isEmpty
                    && NewWorkspaceRequest.plausibleBranch(branch)
            case .chooseExisting:
                return selectedWorkspace != nil
            }
        case .existingChat:
            return chat != nil
        }
    }

    /// Asks for Face ID or the passcode when the app is locked (Settings >
    /// Privacy), before anything about computers, projects, or chats shows.
    func unlock() async -> Bool {
        if UserDefaults(suiteName: "group.so.pen.herdr.remote")?.bool(forKey: "requireFaceID") == true,
           !((try? await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Send to Sheprd")) ?? false) {
            finish(false)
            return false
        }
        chats = WidgetSummary.load().ranked
        chat = chats.first
        computers = (try? ComputerStore.load()) ?? []

        recent = ShareOptionsCache.recentWorkspace
        let cache = ShareOptionsCache.load()
        optionsByComputer = cache.byComputer
        workspacesByComputer = cache.workspacesByComputer
        selectedComputerId = cache.picks.computerId
        selectedProjectPath = cache.picks.projectPath
        worktreeMode = ShareWorktreeMode(rawValue: cache.picks.worktreeMode) ?? .createNew
        selectedWorkspaceId = cache.picks.workspaceId
        selectedAgentId = cache.picks.agentId.isEmpty ? "claude" : cache.picks.agentId
        selectedModelId = cache.picks.modelId
        selectedThoughtId = cache.picks.thoughtId
        selectedModeId = cache.picks.modeId
        autoAccept = cache.picks.autoAccept

        if selectedComputerId.isEmpty || !computers.contains(where: { $0.fingerprint.hex == selectedComputerId }) {
            selectedComputerId = computers.first?.fingerprint.hex ?? ""
        }
        reconcileOptionsDefaults()
        reconcileWorkspaceSelection()
        unlocked = true
        return true
    }

    /// Reads the shared text, link, and pictures, and refreshes options for the
    /// selected computer concurrently.
    func load() async {
        refreshOptionsForSelectedComputer()
        var parts: [String] = []
        for provider in items.flatMap({ $0.attachments ?? [] }) {
            if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier), pictures.count < 4,
               let item = try? await provider.loadItem(forTypeIdentifier: UTType.image.identifier),
               let image = Self.image(item) {
                pictures.append(SharedPicture(image: image))
            } else if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier), pictures.count < 4,
                      let url = try? await provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier) as? URL,
                      let image = Self.image(url as NSURL) {
                pictures.append(SharedPicture(image: image))
            } else if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier),
                      let url = try? await provider.loadItem(forTypeIdentifier: UTType.url.identifier) as? URL,
                      !url.isFileURL {
                parts.append(url.absoluteString)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier),
                      let text = try? await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier) as? String {
                parts.append(text)
            }
        }
        if !parts.isEmpty {
            text = parts.joined(separator: "\n")
        }
        loadingSharedItems = false
    }

    func selectComputer(_ fingerprint: String) {
        guard selectedComputerId != fingerprint else { return }
        selectedComputerId = fingerprint
        problem = nil
        customProjectPath = ""
        if optionsByComputer[fingerprint] == nil {
            selectedProjectPath = ""
        }
        reconcileOptionsDefaults()
        reconcileWorkspaceSelection()
        refreshOptionsForSelectedComputer()
        persistPicks()
    }

    func selectWorktreeMode(_ mode: ShareWorktreeMode) {
        guard worktreeMode != mode else { return }
        worktreeMode = mode
        problem = nil
        reconcileWorkspaceSelection()
        persistPicks()
    }

    func selectWorkspace(_ workspaceId: String) {
        selectedWorkspaceId = workspaceId
        persistPicks()
    }

    func selectProject(_ path: String) {
        selectedProjectPath = path
        customProjectPath = ""
        persistPicks()
    }

    func selectAgent(_ agentId: String) {
        selectedAgentId = agentId
        userPickedModel = false
        userPickedThought = false
        userPickedMode = false
        reconcileAgentDefaults()
        persistPicks()
    }

    func selectModel(_ modelId: String) {
        selectedModelId = modelId
        userPickedModel = true
        persistPicks()
    }

    func selectThought(_ thoughtId: String) {
        selectedThoughtId = thoughtId
        userPickedThought = true
        persistPicks()
    }

    func selectMode(_ modeId: String) {
        selectedModeId = modeId
        userPickedMode = true
        persistPicks()
    }

    func removePicture(_ id: UUID) {
        pictures.removeAll { $0.id == id }
    }

    func refreshOptionsForSelectedComputer() {
        optionsTask?.cancel()
        workspacesTask?.cancel()
        guard let computer = selectedComputer else {
            loadingOptions = false
            loadingWorkspaces = false
            return
        }
        let fp = computer.fingerprint.hex
        loadingOptions = true
        loadingWorkspaces = true
        optionsTask = Task {
            do {
                let loaded = try await BackgroundCommands.newOptions(computer: fp)
                guard !Task.isCancelled else { return }
                optionsByComputer[fp] = loaded
                ShareOptionsCache.recordOptions(loaded, forComputer: fp)
                if selectedComputerId == fp {
                    reconcileOptionsDefaults()
                }
            } catch {
                guard !Task.isCancelled else { return }
                if selectedComputerId == fp && optionsByComputer[fp] == nil && worktreeMode == .createNew {
                    problem = error.localizedDescription
                }
            }
            if selectedComputerId == fp {
                loadingOptions = false
            }
        }
        workspacesTask = Task {
            do {
                let home = try await BackgroundCommands.home(computer: fp)
                guard !Task.isCancelled else { return }
                recent = RecentWorkspace.latest(local: recent, homes: [(computer.device, home)])
                let mapped = home.workspaces.map(ShareOptionsCache.CachedWorkspace.init(workspace:))
                workspacesByComputer[fp] = mapped
                ShareOptionsCache.recordWorkspaces(from: home, forComputer: fp)
                if selectedComputerId == fp {
                    reconcileWorkspaceSelection()
                }
            } catch {
                guard !Task.isCancelled else { return }
                if selectedComputerId == fp && (workspacesByComputer[fp] ?? []).isEmpty && worktreeMode == .chooseExisting {
                    problem = error.localizedDescription
                }
            }
            if selectedComputerId == fp {
                loadingWorkspaces = false
            }
        }
    }

    func send() {
        guard canSend else { return }
        let prompt = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawImages = pictures.map(\.image)
        guard !prompt.isEmpty || !rawImages.isEmpty else { return }

        sending = true
        problem = nil
        persistPicks()

        switch destination {
        case .worktree:
            guard let computer = selectedComputer else {
                sending = false
                return
            }
            let agent = selectedAgent
            let start = buildChatStart(for: agent)
            let computerId = computer.fingerprint.hex
            switch worktreeMode {
            case .createNew:
                let trimmedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
                let request = NewWorkspaceRequest(
                    cwd: effectiveProjectPath,
                    branch: branch.trimmingCharacters(in: .whitespacesAndNewlines),
                    agent: agent?.id ?? (selectedAgentId.isEmpty ? "codex" : selectedAgentId),
                    prompt: prompt,
                    start: usesProvider ? start : nil,
                    title: trimmedTitle.isEmpty ? nil : trimmedTitle,
                    opens: terminal == nil ? nil : .shell,
                    backend: backend, base: base?.commit, terminal: terminal
                )
                let repo = currentWorkspaces.first { $0.cwd == request.cwd }?.repoLabel
                let choices = RecentWorkspace.Made(device: computer.device, workspace: RecentWorkspace(
                    folder: request.cwd, project: repo ?? URL(filePath: request.cwd).lastPathComponent,
                    start: "new_branch", opens: (request.opens ?? .chat).rawValue,
                    agent: request.agent, updatedMs: 0,
                    backend: request.backend?.rawValue ?? preferredBackend ?? recent?.workspace.backend,
                    terminal: request.terminal
                ))
                statusText = rawImages.isEmpty ? "Starting worktree & agent…" : "Preparing & uploading screenshots…"
                Task { [self] in
                    do {
                        let jpegs = await Self.prepareJPEGs(rawImages)
                        guard !prompt.isEmpty || !jpegs.isEmpty else {
                            throw BackgroundCommands.Failure.rejected("Could not prepare shared screenshot.")
                        }
                        try await BackgroundCommands.startWorktreeFromShare(
                            request,
                            choices: choices,
                            pictures: jpegs,
                            computer: computerId,
                            onStep: { [weak self] step in
                                let label: String = switch step {
                                case .fetching: "Fetching branch…"
                                case .checkingOut: "Creating Git worktree…"
                                case .opening: "Opening workspace…"
                                case .startingChat: "Starting agent & sending prompt…"
                                case .done: "Sent to agent"
                                case .failed: "Creation failed"
                                case .working: "Working…"
                                }
                                Task { @MainActor in self?.statusText = label }
                            }
                        )
                        finish(true)
                    } catch {
                        problem = error.localizedDescription
                        statusText = nil
                        sending = false
                    }
                }
            case .chooseExisting:
                guard let workspace = selectedWorkspace else {
                    sending = false
                    return
                }
                let request = NewChatRequest(
                    agent: agent?.id ?? selectedAgentId,
                    prompt: prompt,
                    start: start
                )
                statusText = rawImages.isEmpty ? "Starting agent in \(workspace.label)…" : "Uploading screenshots & starting agent…"
                Task {
                    do {
                        let jpegs = await Self.prepareJPEGs(rawImages)
                        guard !prompt.isEmpty || !jpegs.isEmpty else {
                            throw BackgroundCommands.Failure.rejected("Could not prepare shared screenshot.")
                        }
                        try await BackgroundCommands.startChatInWorktreeFromShare(
                            request,
                            workspace: workspace.id,
                            pictures: jpegs,
                            computer: computerId
                        )
                        finish(true)
                    } catch {
                        problem = error.localizedDescription
                        statusText = nil
                        sending = false
                    }
                }
            }
        case .existingChat:
            guard let chat else {
                sending = false
                return
            }
            statusText = rawImages.isEmpty ? "Sending to chat…" : "Preparing & sending screenshots…"
            Task {
                do {
                    let jpegs = await Self.prepareJPEGs(rawImages)
                    guard !prompt.isEmpty || !jpegs.isEmpty else {
                        throw BackgroundCommands.Failure.rejected("Could not prepare shared screenshot.")
                    }
                    try await BackgroundCommands.sendPrompt(
                        prompt,
                        pictures: jpegs,
                        computer: chat.computerId,
                        pane: chat.pane
                    )
                    finish(true)
                } catch {
                    problem = error.localizedDescription
                    statusText = nil
                    sending = false
                }
            }
        }
    }

    private nonisolated static func prepareJPEGs(_ images: [UIImage]) async -> [Data] {
        guard !images.isEmpty else { return [] }
        return await Task.detached(priority: .userInitiated) {
            images.compactMap { PreparedImage($0)?.jpeg }
        }.value
    }

    func cancel() {
        optionsTask?.cancel()
        workspacesTask?.cancel()
        finish(false)
    }

    private func buildChatStart(for agent: AgentChoice?) -> ChatStart? {
        let model = selectedModelId.isEmpty ? nil : selectedModelId
        let thought = selectedThoughtId.isEmpty ? nil : selectedThoughtId
        let mode = selectedModeId.isEmpty ? nil : selectedModeId
        guard model != nil || thought != nil || mode != nil || autoAccept else {
            return nil
        }
        return ChatStart(
            mode: mode,
            option: agent?.modeOption,
            autoAccept: autoAccept,
            model: model,
            modelOption: agent?.modelOption,
            thoughtLevel: thought,
            thoughtOption: agent?.thoughtOption
        )
    }

    private func reconcileOptionsDefaults() {
        guard let options = currentOptions else { return }
        if selectedProjectPath.isEmpty || !options.folders.contains(selectedProjectPath) {
            selectedProjectPath = options.recent.first ?? options.folders.first ?? ""
        }
        if !options.agents.contains(where: { $0.id == selectedAgentId }) {
            selectedAgentId = options.agent(preferring: selectedAgentId)?.id ?? "claude"
        }
        reconcileAgentDefaults()
    }

    private func reconcileAgentDefaults() {
        guard let agent = selectedAgent else {
            selectedModelId = ""
            selectedThoughtId = ""
            selectedModeId = ""
            return
        }
        if !userPickedModel && !agent.models.contains(where: { $0.id == selectedModelId }) {
            selectedModelId = agent.defaultModel ?? agent.models.first?.id ?? ""
        } else if !selectedModelId.isEmpty && !agent.models.contains(where: { $0.id == selectedModelId }) {
            selectedModelId = ""
        }
        if !userPickedThought && !agent.thoughtLevels.contains(where: { $0.id == selectedThoughtId }) {
            selectedThoughtId = agent.defaultThought ?? agent.thoughtLevels.first?.id ?? ""
        } else if !selectedThoughtId.isEmpty && !agent.thoughtLevels.contains(where: { $0.id == selectedThoughtId }) {
            selectedThoughtId = ""
        }
        if !userPickedMode && !agent.modes.contains(where: { $0.id == selectedModeId }) {
            selectedModeId = agent.defaultMode ?? agent.modes.first?.id ?? ""
        } else if !selectedModeId.isEmpty && !agent.modes.contains(where: { $0.id == selectedModeId }) {
            selectedModeId = ""
        }
    }

    private func reconcileWorkspaceSelection() {
        let available = currentWorkspaces
        if selectedWorkspaceId.isEmpty || !available.contains(where: { $0.id == selectedWorkspaceId }) {
            selectedWorkspaceId = available.first?.id ?? ""
        }
    }

    private func persistPicks() {
        ShareOptionsCache.savePicks(ShareOptionsCache.Picks(
            computerId: selectedComputerId,
            projectPath: selectedProjectPath,
            worktreeMode: worktreeMode.rawValue,
            workspaceId: selectedWorkspaceId,
            agentId: selectedAgentId,
            modelId: selectedModelId,
            thoughtId: selectedThoughtId,
            modeId: selectedModeId,
            autoAccept: autoAccept
        ))
    }

    /// A shared picture arrives as data, a file, or an image, by app.
    private static func image(_ item: NSSecureCoding) -> UIImage? {
        switch item {
        case let image as UIImage: image
        case let data as Data: UIImage(data: data)
        case let url as URL: (try? Data(contentsOf: url)).flatMap(UIImage.init(data:))
        default: nil
        }
    }
}
