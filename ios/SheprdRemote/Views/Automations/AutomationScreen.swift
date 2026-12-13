import SwiftUI
import SheprdRemoteCore

extension Fleet {
    func automationInventory(_ device: String, script: String? = nil) async throws -> AutomationInventory {
        let suffix = script.map { "?script=\($0)" } ?? ""
        return try await call(device) { client, token in
            try await client.send("GET", "/api/v2/automations\(suffix)", bearer: token, timeout: 35)
        }
    }

    func automationAction(_ device: String, _ intent: AutomationIntent) async throws -> AutomationAnswer {
        try await call(device) { client, token in
            try await client.send("POST", "/api/v2/automations/actions", body: intent, bearer: token, timeout: 35)
        }
    }
}

struct AutomationScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    let device: String
    var workspace: String?
    var scriptID: String?
    var watchPane: String?
    var watch: AutomationWatch?
    @State private var snapshot: AutomationInventory?
    @State private var observed: Date?
    @State private var errorText: String?
    @State private var message: String?
    @State private var busy = false
    @State private var loading = false
    @State private var project: String?
    @State private var selected = false
    @State private var intent: AutomationIntent?
    @State private var trigger = 0
    @State private var target = ""
    @State private var editor = false
    @State private var generation = UUID()
    @State private var pending: PendingAutomationRun?
    @State private var refresh = UUID()
    private var waiting: Bool { pending?.waiting == true }

    private var machine: Fleet.Machine? { model.fleet.machines.first { $0.id == device } }
    private var online: Bool { machine.map { Fleet.isOnline($0.status) && !$0.stale } ?? false }
    private var host: String { machine?.computer.name ?? "Computer" }
    private var fresh: Bool { online && errorText == nil && !loading && !busy && phase == .active }

    var body: some View {
        List {
            Section {
                Label(host, systemImage: "desktopcomputer").font(.headline)
                if !online { Label("Offline · Saved summary only", systemImage: "wifi.slash") }
                if let observed { Text("Last checked \(observed.formatted())").font(.caption).foregroundStyle(.secondary) }
                if loading || busy { ProgressView(busy ? "Submitting to \(host)…" : "Reading automations…") }
                if let message { Text(message) }
                if let errorText { Text(errorText).foregroundStyle(Tokens.StatusInk.blocked) }
                if let pending {
                    if pending.waiting {
                        Text("Waiting for a new run in history…")
                    } else {
                        Text("Submission unresolved. Check history on this computer before running again.")
                        Button("I checked history") { self.pending = nil; message = nil }.disabled(!fresh)
                    }
                }
                if errorText != nil || pending != nil {
                    Button("Refresh history") { Task { await load() } }.disabled(!online || busy || loading)
                }
            }
            if let snapshot {
                if !snapshot.running {
                    Label("Scheduler stopped. Start it on the computer.", systemImage: "pause.circle")
                } else if snapshot.paused {
                    Label("All schedules paused on this computer", systemImage: "pause.circle")
                }
                if let watchPane, let watch {
                    if let seed = snapshot.watchDraft(pane: watchPane, watch: watch) {
                        if let existing = snapshot.scripts.first(where: {
                            $0.binding?.chat == seed.binding?.chat && $0.binding?.watch?.number == watch.number &&
                            $0.binding?.watch?.slug.lowercased() == watch.slug.lowercased()
                        }) {
                            NavigationLink {
                                AutomationScreen(device: device, scriptID: existing.id)
                            } label: {
                                Label("Manage watch #\(watch.number) · \(existing.state)", systemImage: "eye")
                            }
                            if let reason = existing.reason { Text(reason) }
                        } else {
                            NavigationLink {
                                AutomationEditor(device: device, host: host, inventory: snapshot,
                                    repo: seed.repo, script: nil, seed: seed)
                            } label: { Label("Choose events for #\(watch.number)", systemImage: "eye") }
                            .disabled(!fresh)
                        }
                    } else {
                        Text("Connect an eligible native chat in an open, registered checkout. Update the computer if needed.")
                    }
                } else if scriptID == nil { catalog(snapshot) }
                else if let script = snapshot.scripts.first { details(script, snapshot) }
            }
        }
        .navigationTitle(watch != nil ? "Watch for changes" : scriptID == nil ? "Automations" : snapshot?.scripts.first?.name ?? "Automation")
        .refreshable { await load() }
        .task(id: "\(refresh)-\(online)-\(phase)-\(editor)-\(machine?.connectionID?.uuidString ?? "")") {
            generation = UUID()
            loading = false
            if machine == nil || machine?.status == .revoked { snapshot = nil }
            guard online, phase == .active, !editor else {
                intent = nil
                if scriptID != nil && !editor { snapshot = nil }
                return
            }
            await load()
            while !Task.isCancelled && errorText == nil && (waiting || snapshot?.scripts.contains(where: { $0.running != nil }) == true) {
                do { try await Task.sleep(for: .seconds(waiting ? 2 : 5)) } catch { return }
                if intent == nil && !busy { await load() }
                if errorText != nil { return }
            }
        }
        .toolbar {
            if watch == nil, scriptID == nil, let snapshot, !snapshot.repos.isEmpty {
                Button("New automation", systemImage: "plus") { editor = true }.disabled(!fresh)
            }
        }
        .sheet(item: $intent) { item in confirmation(item) }
        .navigationDestination(isPresented: $editor) {
            if let inventory = snapshot {
                AutomationEditor(device: device, host: host, inventory: inventory,
                                 repo: project, script: scriptID == nil ? nil : inventory.scripts.first)
            }
        }
    }

    private func confirmation(_ item: AutomationIntent) -> some View {
        NavigationStack {
            Form {
                if let script = snapshot?.scripts.first {
                    Section("On \(host)") {
                        Text(script.name).font(.headline)
                        Text(script.repo ?? "Personal").font(.footnote)
                        Text("Approved revision \(script.hash.prefix(12))").font(.caption.monospaced())
                        if item.request.action == "run" {
                            if let t = script.triggers.first(where: { $0.index == item.request.trigger }) { Text(t.label) }
                            if let space = snapshot?.targets.first(where: { $0.id == item.request.target }) {
                                Text(space.label)
                                Text(space.cwd).font(.footnote)
                            } else { Text("Runs the entire approved action without an item filter.") }
                            Text("Agent steps can spend tokens. Reused chats may queue a prompt.")
                            Text(verbatim: script.plan ?? "").font(.caption.monospaced()).textSelection(.enabled)
                        } else if let runID = item.request.run {
                            Text("Stop run #\(runID). Completed changes remain.")
                        } else {
                            Text("Only future firings change. Existing runs continue and missed firings are skipped.")
                        }
                    }
                    Button(item.request.action == "run" ? "Run once on \(host)" : item.request.action.capitalized) {
                        intent = nil
                        submit(item)
                    }.disabled(!fresh)
                }
            }
            .navigationTitle("Confirm \(item.request.action)")
            .toolbar { Button("Cancel") { intent = nil } }
        }
    }

    @ViewBuilder private func catalog(_ data: AutomationInventory) -> some View {
        Section {
            Picker("Project", selection: $project) {
                Text("All projects").tag(String?.none)
                ForEach(data.repos, id: \.self) { Text($0).tag(Optional($0)) }
                Text("Personal").tag(Optional(""))
            }
            VStack(alignment: .leading) {
                LabeledContent("Daily tokens", value: "\(data.today.formatted()) / \(data.limit.formatted())")
                ProgressView(value: min(Double(data.today) / Double(max(data.limit, 1)), 1))
                Text("\(data.agents) concurrent agents · Host local day").font(.caption)
            }
        }
        let scripts = data.scripts.filter { project == nil || ($0.repo ?? "") == project }
        if scripts.isEmpty {
            ContentUnavailableView("No automations", systemImage: "bolt", description: Text(data.repos.isEmpty ? "Choose repositories in Runs on at the computer." : "Try another project or create an automation."))
        }
        ForEach(Set(scripts.map { $0.repo ?? "" }).sorted(), id: \.self) { repo in
            Section(repo.isEmpty ? "Personal" : repo) {
                ForEach(scripts.filter { ($0.repo ?? "") == repo }) { script in
                    NavigationLink {
                        AutomationScreen(device: device, workspace: workspace, scriptID: script.id)
                    } label: {
                        VStack(alignment: .leading, spacing: Tokens.Space.s) {
                            Text(script.name).font(.body.weight(.medium))
                            if data.ready, online, errorText == nil, let next = script.next {
                                Text("Next \(Date(timeIntervalSince1970: Double(next)).formatted())").font(.subheadline)
                            }
                            Text(script.reason ?? script.triggers.first?.label ?? "No trigger")
                                .font(.caption).foregroundStyle(.secondary)
                            HStack {
                                if let last = script.last { Text(last.date, style: .relative).font(.caption) }
                                Spacer()
                                status(script)
                            }
                        }
                    }.disabled(!online)
                }
            }
        }
    }

    private func status(_ script: AutomationScript) -> some View {
        let failed = ["Failed", "Stopped", "Halted", "Invalid"].contains(script.status)
        let working = ["Running", "Watching", "Needs approval"].contains(script.status)
        let done = script.status == "Completed"
        return Pill(text: script.status,
                    color: failed ? Tokens.Status.blocked : working ? Tokens.Status.working : done ? Tokens.Status.done : Tokens.Status.unknown,
                    ink: failed ? Tokens.StatusInk.blocked : working ? Tokens.StatusInk.working : done ? Tokens.StatusInk.done : Tokens.StatusInk.unknown,
                    symbol: failed ? "exclamationmark.circle" : working ? "clock" : done ? "checkmark" : "bolt")
    }

    @ViewBuilder private func details(_ script: AutomationScript, _ data: AutomationInventory) -> some View {
        let spaces = data.spaces(for: script)
        let chosen = script.triggers.first { $0.index == trigger }
        let needsSpace = chosen?.for_each == "space"
        let match = spaces.contains { $0.id == target }
        Section(script.repo ?? "Personal") {
            status(script)
            if let reason = script.reason { Text(reason) }
            if script.state == "awaiting-approval" { Text("Review and approve the full plan on \(host).") }
            ForEach(script.triggers) { item in
                VStack(alignment: .leading) {
                    Text(item.label)
                    if data.ready, let next = item.next {
                        Text("Next \(Date(timeIntervalSince1970: Double(next)).formatted())").font(.caption)
                    }
                }
            }
            if let caps = script.caps {
                Text("\(caps.agents_per_run) agents per run · \(caps.wall_time_seconds)s limit")
                Text("Daily tokens \(script.tokens?.formatted() ?? "unknown") / \(caps.tokens_per_day.formatted())")
            }
            if let plan = script.plan {
                DisclosureGroup("Host plan") { Text(verbatim: plan).font(.caption.monospaced()).textSelection(.enabled) }
            }
        }
        Section {
            if script.verified == false {
                Text("Review changed source or worktree setup commands on desktop.")
            }
            if let watch = script.binding?.watch {
                Label("\(watch.slug) #\(watch.number)", systemImage: "eye")
                if let detail = script.last?.detail { Text(detail).font(.footnote) }
                Text("Stop watching discards waiting updates. A message already sent continues.")
            }
            if script.binding?.watch == nil && script.canRun {
                if script.triggers.count > 1 {
                    Picker("Trigger", selection: $trigger) {
                        ForEach(script.triggers) { Text($0.label).tag($0.index) }
                    }
                }
                if needsSpace {
                    Picker("Workspace", selection: $target) {
                        Text("Select one").tag("")
                        ForEach(spaces) { Text("\($0.label) · \($0.cwd)").tag($0.id) }
                    }
                }
                if chosen?.supportsRun == true {
                    Button("Run now", systemImage: "play") {
                        confirm("run", script, target: needsSpace ? target : nil)
                    }.disabled(!data.ready || (needsSpace && !match) || pending != nil)
                } else { Text("Use desktop for this input type.") }
            }
            if let run = script.running {
                Button("Stop run #\(run)", role: .destructive) { confirm("stop", script) }.disabled(!data.running)
            }
            if script.state == "active" || script.state == "paused" {
                let pause = script.state == "active"
                Button(pause ? "Pause scheduling" : "Resume scheduling") {
                    confirm(pause ? "pause" : "resume", script)
                }.disabled(!data.ready || (!pause && script.verified != true))
            }
            if script.state == "disabled" || script.state == "active" || (script.binding?.watch != nil && script.state == "paused") {
                let enabling = script.state == "disabled"
                Button(script.binding?.watch != nil ? (enabling ? "Restart watch" : "Stop watching") : (enabling ? "Enable script" : "Disable script")) {
                    confirm(enabling ? "enable" : "disable", script)
                }.disabled(!data.ready || (enabling && script.verified != true))
            }
            if script.source != nil && script.running == nil {
                Button("Edit schedule or script") { editor = true }
            }
        }.disabled(!fresh)
        Section("Recent runs") {
            if script.runs?.isEmpty != false { Text("No runs yet") }
            ForEach(script.runs ?? []) { run in
                NavigationLink {
                    AutomationRunScreen(device: device, host: host, id: run.id)
                } label: {
                    VStack(alignment: .leading) {
                        Text("\(run.state.capitalized) · \(run.date.formatted())")
                        Text(run.detail ?? run.reason).font(.caption).lineLimit(3)
                    }
                }
            }
        }
    }

    private func confirm(_ action: String, _ script: AutomationScript, target: String? = nil) {
        intent = AutomationIntent(request: AutomationRequest(action: action, script: script.id, hash: script.hash,
            trigger: action == "run" ? trigger : nil, target: target, run: action == "stop" ? script.running : nil))
    }

    private func submit(_ item: AutomationIntent) {
        guard fresh else { return }
        busy = true
        let previous = snapshot?.scripts.first?.runs?.map(\.id).max() ?? 0
        Task {
            do {
                message = try await model.fleet.automationAction(device, item).message
                if item.request.action == "run" { pending = PendingAutomationRun(previous: previous) }
            } catch {
                message = "\(error.localizedDescription) Check history before trying again."
                if item.request.action == "run" { pending = PendingAutomationRun(previous: previous, remaining: 0) }
            }
            busy = false
            refresh = UUID()
        }
    }

    private func load() async {
        guard online, !busy, !loading, intent == nil, !Task.isCancelled else { return }
        let current = UUID()
        generation = current
        loading = true
        defer { if generation == current { loading = false } }
        do {
            let data = try await model.fleet.automationInventory(device, script: scriptID)
            guard generation == current, online, !Task.isCancelled else { return }
            if !selected {
                if let workspace, let space = data.targets.first(where: { $0.workspace == workspace }) {
                    project = space.repo
                    target = space.id
                }
                selected = true
            }
            if let submission = pending {
                pending = submission.afterRefresh(data.scripts.first?.runs ?? [])
                if pending == nil { message = nil }
            }
            snapshot = data
            observed = Date()
            errorText = nil
        } catch {
            if generation == current && !Task.isCancelled {
                pending?.remaining = 0
                errorText = "\(error.localizedDescription) Check that this computer supports mobile automations."
            }
        }
    }
}
