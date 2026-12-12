import SheprdRemoteCore
import SwiftUI

/// A quick question to an agent, over the keyboard with the tab dimmed
/// behind it. It starts in no project, as a temporary chat; picking one
/// starts a new worktree of it instead. The agent and computer are the last
/// ones used. What is typed stays when it is closed.
struct AskComposer: View {
    @Environment(AppModel.self) private var model
    let close: () -> Void
    @State private var device: String?
    @State private var options: NewOptions?
    @State private var agent = ""
    @State private var project: AskQuestion.Project?
    /// The computer `options` came from.
    @State private var loadedFrom: String?
    @State private var problem: String?
    @State private var dictation = Dictation()
    /// The draft before dictation began, which dictated words follow.
    @State private var beforeDictation = ""
    /// Counts sends, for the haptic.
    @State private var sends = 0
    @FocusState private var focused: Bool

    var body: some View {
        ZStack(alignment: .bottom) {
            Button(action: close) { Color.black.opacity(0.45).contentShape(.rect) }
                .buttonStyle(.plain)
                .ignoresSafeArea()
                .accessibilityLabel("Close")
            card
        }
        .onAppear {
            model.quick.showing = true
            if device == nil { device = model.findComputer }
            focused = true
        }
        .onDisappear {
            model.quick.showing = false
            Task { await dictation.stop() }
        }
        // Sent, perhaps from a composer since closed and opened again.
        .onChange(of: model.quick.sent) { close() }
        // One that was not connected when this opened, or came back.
        .onChange(of: online.map(\.id)) { if device == nil { device = model.findComputer } }
        .task(id: Reach(device: device, online: connected)) { await load() }
        .onChange(of: dictation.text) { _, words in
            guard dictation.active || !words.isEmpty else { return }
            model.quick.draft = beforeDictation.isEmpty ? words : beforeDictation + " " + words
        }
        .haptic(.start, trigger: dictation.phase == .listening) { _, now in now }
        .haptic(.impact(weight: .light), trigger: sends)
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape, close)
    }

    private var card: some View {
        @Bindable var quick = model.quick
        return VStack(alignment: .leading, spacing: Tokens.Space.s) {
            TextField("Ask anything…", text: $quick.draft, axis: .vertical)
                .lineLimit(1...6)
                .focused($focused)
                .disabled(sending)
                .padding(.horizontal, Tokens.Space.xs)
                .accessibilityIdentifier("askField")
            if let note {
                Text(note.text).font(.caption)
                    .foregroundStyle(note.failed ? AnyShapeStyle(.red) : AnyShapeStyle(.secondary))
                    .padding(.horizontal, Tokens.Space.xs)
            }
            HStack(spacing: Tokens.Space.s) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: Tokens.Space.s) {
                        projectMenu
                        agentMenu
                        if online.count > 1 || !connected && !online.isEmpty { computerMenu }
                    }
                    // A menu tints its label; the chips read as text.
                    .buttonStyle(.plain)
                }
                .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                .disabled(sending)
                trailingButton
            }
        }
        .padding(.horizontal, Tokens.Space.l)
        .padding(.top, Tokens.Space.xl).padding(.bottom, Tokens.Space.xs)
        .glassEffect(.regular, in: .rect(cornerRadius: Tokens.Radius.lg))
        .padding(.horizontal, Tokens.Space.l).padding(.bottom, Tokens.Space.m)
    }

    private struct Reach: Hashable {
        var device: String?
        var online: Bool
    }

    private var sending: Bool { model.quick.sending }

    // MARK: What it says

    /// Why it did not go, else what sending does.
    private var note: (text: String, failed: Bool)? {
        if let problem = model.quick.problem ?? problem { return (problem, true) }
        if case let .failed(reason) = dictation.phase { return (reason, false) }
        if online.isEmpty { return ("No computer is connected.", true) }
        if !connected { return ("\(name(device)) is not connected.", true) }
        guard let options else { return nil }
        if options.agents.isEmpty { return ("\(name(device)) has no agent to ask.", true) }
        if let project { return ("Starts a new worktree of \(project.label).", false) }
        return options.asks == true ? ("Closes by itself after 30 idle minutes.", false) : nil
    }

    private var online: [Fleet.Machine] {
        model.fleet.machines.filter { if case .online = $0.status { true } else { false } }
    }

    private var connected: Bool { online.contains { $0.id == device } }

    private func name(_ device: String?) -> String {
        model.fleet.machines.first { $0.id == device }.map { model.displayName($0.computer) } ?? "This computer"
    }

    private var chosen: AgentChoice? { options?.agents.first { $0.id == agent } }

    private var question: String { model.quick.draft.trimmingCharacters(in: .whitespacesAndNewlines) }

    // MARK: Choices

    private var projectMenu: some View {
        Menu {
            Picker("Project", selection: $project) {
                Text("No Project").tag(AskQuestion.Project?.none)
                ForEach(projects) { Text($0.label).tag(Optional($0)) }
            }
            // Branches, pull requests, and other folders are its form's.
            Button("More Options…", systemImage: "slider.horizontal.3") {
                close()
                model.creating = .workspace(device: device, folder: project?.folder)
            }
        } label: {
            ChoiceChip(title: project?.label ?? "No project") {
                Image(systemName: project == nil ? "bubble.left" : "folder").foregroundStyle(.secondary)
            }
        }
        .accessibilityLabel("Project")
        .accessibilityValue(project?.label ?? "None")
        .accessibilityIdentifier("askProject")
    }

    private var projects: [AskQuestion.Project] {
        AskQuestion.projects(online.first { $0.id == device }?.home, folders: options?.folders ?? [])
    }

    private var agentMenu: some View {
        Menu {
            Picker("Agent", selection: $agent) {
                ForEach(options?.agents ?? []) { Text($0.name).tag($0.id) }
            }
            if let chosen {
                // The mode carried over from the last chat, as the forms
                // show it, to be changed before it starts.
                Section("New \(chosen.name) chats start in") { StartChoiceItems(agent: chosen.name) }
            }
        } label: {
            ChoiceChip(title: chosen?.name ?? "Agent") {
                AgentIcon(agent: agent.isEmpty ? nil : agent, size: Tokens.Size.agentIconSmall)
                if bypasses {
                    Image(systemName: "bolt.shield.fill").foregroundStyle(.red)
                }
            }
        }
        .disabled(options == nil)
        .accessibilityLabel("Agent")
        .accessibilityValue("\(chosen?.name ?? "Loading")\(bypasses ? ", bypasses permissions" : "")")
    }

    private var bypasses: Bool { chosen.map { model.startChoice(for: $0.name).bypasses } ?? false }

    private var computerMenu: some View {
        Menu {
            Picker("Computer", selection: $device) {
                ForEach(online) { Text(model.displayName($0.computer)).tag(Optional($0.id)) }
            }
        } label: {
            ChoiceChip(title: name(device)) {
                Image(systemName: "desktopcomputer").foregroundStyle(.secondary)
            }
        }
        .accessibilityLabel("Computer")
        .accessibilityValue(name(device))
    }

    @ViewBuilder private var trailingButton: some View {
        if sending {
            ProgressView().frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
                .accessibilityLabel("Asking")
        } else if dictation.active {
            Button {
                Task { await dictation.stop() }
            } label: {
                Image(systemName: dictation.phase == .preparing ? "ellipsis" : "stop.fill")
                    .symbolEffect(.pulse, isActive: dictation.phase == .listening)
            }
            .buttonStyle(ComposerCircleStyle(fill: .red, ink: .white))
            .accessibilityLabel("Stop dictating")
        } else if question.isEmpty {
            Button {
                beforeDictation = ""
                Task { await dictation.start() }
            } label: {
                Image(systemName: "mic").font(.title3).foregroundStyle(.secondary)
                    .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS).contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dictate")
        } else {
            Button(action: send) { Image(systemName: "arrow.up") }
                .buttonStyle(ComposerCircleStyle())
                .disabled(chosen == nil || !connected)
                .accessibilityLabel("Send")
                .accessibilityIdentifier("askSend")
        }
    }

    // MARK: Actions

    /// What the computer offers: at once as it last said, then as it says
    /// now.
    private func load() async {
        problem = nil
        // The same computer back again keeps what was picked on it.
        if loadedFrom != device {
            loadedFrom = device
            project = nil
            options = nil
        }
        guard let device, connected else { return }
        if let known = model.voiceOptions[device] { show(known) }
        do {
            let loaded = try await model.fleet.newOptions(device)
            guard !Task.isCancelled else { return }
            model.voiceOptions[device] = loaded
            show(loaded)
        } catch where !Task.isCancelled {
            problem = error.localizedDescription
        } catch {}
    }

    private func show(_ loaded: NewOptions) {
        options = loaded
        agent = loaded.agent(preferring: [agent, model.recentAgent, "claude"])?.id ?? ""
    }

    private func send() {
        guard !sending, let device, let options, let choice = chosen else { return }
        sends += 1
        model.sendQuestion(on: device, options: options, agent: choice, project: project)
    }
}
