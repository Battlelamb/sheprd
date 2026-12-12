import SwiftUI

struct AutomationRunScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    let device, host: String
    let id: Int
    @State private var record: AutomationRecord?
    @State private var problem: String?

    private var online: Bool {
        model.fleet.machines.first(where: { $0.id == device }).map { Fleet.isOnline($0.status) && !$0.stale } ?? false
    }

    var body: some View {
        List {
            if let problem { Text(problem).foregroundStyle(Tokens.StatusInk.blocked) }
            if !online { Text("Reconnect to read step output.") }
            else if let record {
                let run = record.run
                Section(host) {
                    Text("\(run.state.capitalized) · \(run.trigger ?? run.reason)").font(.headline)
                    Text(run.date.formatted())
                    if let end = run.finished { LabeledContent("Duration", value: "\(end - run.started)s") }
                    LabeledContent("Agent tokens", value: run.tokens?.formatted() ?? "Unknown")
                    if let detail = run.detail { Text(verbatim: detail) }
                }
                ForEach(record.steps) { step in
                    Section("Step \(step.position) · \(step.state)") {
                        Text(verbatim: step.summary)
                        if let exit = step.exit { LabeledContent("Exit", value: "\(exit)") }
                        if !step.log.isEmpty {
                            DisclosureGroup("Output tail · up to 16 KiB, 200 lines") {
                                Text(verbatim: step.log).font(.caption.monospaced()).textSelection(.enabled)
                            }
                        }
                        if let agent = step.agent, problem == nil {
                            let key = PaneKey(device: device, pane: agent.pane)
                            if agent.chat && model.fleet.chatItems.contains(where: { $0.key == key && $0.workspace.id == agent.workspace }) {
                                NavigationLink {
                                    Route.chat(key, title: "Automation").screen.makesRoomForConnectionToast().offStackPath()
                                } label: { Text("Open agent") }
                            } else if !agent.chat && model.fleet.terminalItems.contains(where: {
                                $0.computer.device == device && $0.workspace.id == agent.workspace && $0.terminal.panes.contains { $0.pane == agent.pane }
                            }) {
                                NavigationLink {
                                    Route.term(key, title: "Automation").screen.makesRoomForConnectionToast().offStackPath()
                                } label: { Text("Open terminal") }
                            } else { Text("Original agent no longer available.") }
                        } else if step.had_agent == true { Text("Original agent no longer available.") }
                    }
                }
            } else if problem == nil { ProgressView("Reading run…") }
        }
        .navigationTitle("Run #\(id)")
        .refreshable { await load() }
        .task(id: "\(online)-\(phase)") {
            guard online, phase == .active else { record = nil; return }
            repeat {
                await load()
                guard record?.run.state == "running", problem == nil else { break }
                do { try await Task.sleep(for: .seconds(4)) } catch { break }
            } while !Task.isCancelled
        }
    }

    private func load() async {
        guard online else { return }
        do {
            let result: AutomationRecord = try await model.fleet.call(device) { client, token in
                try await client.send("GET", "/api/v2/automations/runs/\(id)", bearer: token)
            }
            guard !Task.isCancelled, online else { return }
            record = result
            problem = nil
        } catch { if !Task.isCancelled { problem = error.localizedDescription } }
    }
}
