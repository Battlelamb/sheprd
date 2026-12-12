import SwiftUI

struct MCPSettings: View {
    @Environment(AppModel.self) private var app
    @AppStorage("mcp.selectedComputer") private var device = ""
    @State private var sessions: [String: MCPModel] = [:]

    var body: some View {
        List {
            Section {
                Picker("Computer", selection: $device) {
                    Text("Choose a computer").tag("")
                    ForEach(app.fleet.machines) { machine in
                        Text(app.displayName(machine.computer)).tag(machine.id)
                    }
                }
            }
            if let session = sessions[device], app.fleet.machines.contains(where: { $0.id == device }) {
                MCPHome(model: session).id(device)
            } else {
                EmptyState(symbol: "desktopcomputer", title: "Select a paired computer",
                           message: "Manage the tools available to chats on that computer.")
            }
        }
        .navigationTitle("MCP")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: app.fleet.machines.map(\.id)) {
            if device.isEmpty, app.fleet.machines.count == 1 { device = app.fleet.machines[0].id }
            if !app.fleet.machines.contains(where: { $0.id == device }) { device = "" }
            select()
        }
        .onChange(of: device) { _, _ in select() }
    }

    private func select() {
        guard let machine = app.fleet.machines.first(where: { $0.id == device }) else { return }
        if sessions[device] == nil {
            sessions[device] = MCPModel(device: device, name: app.displayName(machine.computer), fleet: app.fleet)
        }
        sessions[device]?.refresh()
    }
}

/// Reuse a computer-scoped model throughout a push. A response can only
/// update that computer, even when the selection changes during the call.
struct MCPFeedback: View {
    let model: MCPModel
    var body: some View {
        Section {
            Label(model.name, systemImage: "desktopcomputer")
            if !model.online {
                Label("Offline · Last known settings", systemImage: "wifi.slash")
            }
            if let busy = model.busy {
                HStack {
                    ProgressView()
                    Text(busy)
                    Text(model.started, style: .timer).monospacedDigit()
                }
            }
            if let problem = model.problem {
                Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            }
            if let message = model.message {
                Text(message)
                Button("Dismiss") { model.message = nil }
            }
            if let review = model.pending {
                Text(review.stage == "browser" ? "Finish sign-in in the browser on \(model.name)." :
                     review.stage == "working" ? "Applying on \(model.name)…" :
                     "Open Settings → MCP on \(model.name) and choose Refresh to review. Requests expire in 10 minutes.")
                if review.stage == "pending" {
                    Button("Cancel request", role: .destructive) { model.check(cancel: true) }
                        .disabled(model.busy != nil || !model.online)
                }
            }
            Button("Refresh") {
                if model.pending == nil { model.refresh() } else { model.check() }
            }.disabled(model.busy != nil || !model.online)
        }
        .onChange(of: model.online) { _, online in
            if online { model.refresh() }
        }
        .task(id: model.pending?.id) {
            while model.pending != nil && !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(3)) } catch { return }
                if model.problem == nil { model.check() }
            }
        }
    }
}

private struct MCPHome: View {
    let model: MCPModel
    @State private var tab = 0
    @State private var filter = false
    @State private var query = ""
    @State private var sync = false
    var body: some View {
        MCPFeedback(model: model)
        if let data = model.snapshot {
            Section {
                LabeledContent("Gateway", value: data.online ? "Online" : "Unavailable")
                if !data.online {
                    Text("Start or update the gateway on \(model.name) to add servers and manage access.")
                }
                Picker("MCP view", selection: $tab) {
                    Text("Servers").tag(0)
                    Text("Discover").tag(1)
                    Text("Agent tools").tag(2)
                }.pickerStyle(.segmented)
            }
            if tab == 1 {
                MCPDiscover(model: model, data: data)
            } else if tab == 2 {
                MCPAgentTools(model: model, data: data)
            } else {
                servers
                Section("Fleet") {
                    LabeledContent("Sync on \(model.name)", value: data.sync ? "On" : "Off")
                    if model.supports("sync") {
                        Button(data.sync ? "Pause fleet sync…" : "Turn on fleet sync…") { sync = true }
                            .disabled(model.locked)
                            .confirmationDialog("Request a sync change on \(model.name)?", isPresented: $sync) {
                                Button("Request computer review") {
                                    model.submit(MCPRequest(op: "sync", revision: data.sync_revision, enabled: !data.sync))
                                }
                            } message: {
                                Text("Shared changes can reach other computers. Pausing keeps existing copies.")
                            }
                    }
                }
            }
        } else if model.legacy {
            Text("Basic controls only. Update \(model.name) for tool discovery and access settings.")
            servers
        }
    }

    @ViewBuilder private var servers: some View {
        Section("Installed · \(model.rows.count)") {
            TextField("Search added servers", text: $query)
            Toggle("Needs attention", isOn: $filter)
            ForEach(model.rows.filter { (!filter || $0.attention) && (query.isEmpty || $0.name.localizedCaseInsensitiveContains(query)) }) { row in
                NavigationLink {
                    MCPDetail(model: model, id: row.id)
                } label: {
                    Label {
                        VStack(alignment: .leading) {
                            Text(row.name)
                            Text("\(model.snapshot?.connection(row) ?? row.status) · \(row.shared ? "Fleet" : "Local")")
                                .font(.footnote).foregroundStyle(.secondary)
                        }
                    } icon: {
                        SettingsIcon(symbol: row.attention ? "exclamationmark.triangle.fill" : "link",
                                     color: row.attention ? .orange : .teal)
                    }
                }
            }
            if model.rows.isEmpty { Text("No servers on \(model.name)") }
        }
    }
}

private struct MCPAgentTools: View {
    let model: MCPModel
    let data: MCPOverview
    @State private var agent = "codex"
    @State private var folder = ""
    var body: some View {
        Section {
            Picker("Agent", selection: $agent) {
                ForEach(data.agents.keys.sorted(), id: \.self) { id in Text(data.agents[id] ?? id).tag(id) }
            }
            Picker("Workspace folder", selection: $folder) {
                Text("Other and future folders").tag("")
                ForEach(data.folders.keys.sorted(), id: \.self) { id in Text(data.folders[id] ?? id).tag(id) }
            }
        }
        if data.unsupported.contains(agent) {
            Text("Native Pi cannot use MCP. Saved choices stay unchanged.")
        } else if folder.isEmpty || data.folders[folder] != nil {
            ForEach(data.servers) { server in
                Section(server.name) {
                    let tools = data.tools(server, agent: agent, folder: folder)
                    if tools.isEmpty {
                        Text(reason(server))
                    } else {
                        ForEach(tools, id: \.self) { tool in Text(tool).monospaced() }
                    }
                    NavigationLink("Manage \(server.name)") { MCPDetail(model: model, id: server.id) }
                }
            }
        }
        if data.inventory.contains(where: { $0.partial }) { Text("Some tool lists were shortened.") }
        Text("Cached tools for this folder. ACP support depends on the selected adapter. Running clients may need a refresh.")
    }

    private func reason(_ server: MCPServer) -> String {
        if !server.enabled || server.attention { return server.status }
        if let a = server.agents, !a.isEmpty && !a.contains(agent) { return "Agent excluded" }
        if let p = server.policy, !(p.folders[folder] ?? p.future) { return "Folder excluded" }
        return "No cached tools for this selection"
    }
}

struct MCPDetail: View {
    let model: MCPModel
    let id: String
    @State private var confirm: Confirmation?
    private struct Confirmation: Identifiable {
        let id: String
        let detail: String
        let destructive: Bool
        let action: () -> Void
    }
    var body: some View {
        List {
            MCPFeedback(model: model)
            if let row = model.rows.first(where: { $0.id == id }) {
                controls(row).disabled(model.locked)
            } else { Text("Server no longer available") }
        }
        .navigationTitle(model.rows.first(where: { $0.id == id })?.name ?? "MCP")
        .alert(confirm?.id ?? "Review", isPresented: Binding(get: { confirm != nil }, set: { if !$0 { confirm = nil } }), presenting: confirm) { item in
            Button(item.id, role: item.destructive ? .destructive : nil) { item.action() }
            Button("Cancel", role: .cancel) {}
        } message: { item in Text(item.detail) }
    }

    @ViewBuilder private func controls(_ row: MCPServer) -> some View {
        let target = "\(row.name) on \(model.name)"
        let reach = row.shared ? "Shared changes can sync to other computers and require approval there." : "Only this computer will change."
        Section(row.shared ? "Shared with fleet" : "This computer") {
            Text(model.snapshot?.connection(row) ?? row.status)
            if let home = row.home, row.auth == "oauth" { LabeledContent("Sign-in home", value: home) }
            if let peers = row.peers, !peers.isEmpty { Text("Recently connected on " + peers.joined(separator: ", ")) }
            if row.approved {
                Toggle("Enabled", isOn: Binding(get: { row.enabled }, set: { value in
                    confirm = Confirmation(id: "\(value ? "Enable" : "Disable") \(target)", detail: reach, destructive: !value) {
                        model.change(row, enabled: value)
                    }
                })).disabled(!model.supports("enable") || (row.shared && !row.enabled && model.snapshot?.sync == false))
            } else if model.supports("approve") {
                Button("Request review on \(model.name)") { review(row, "approve") }
            } else { Text("Review this target in Settings → MCP on \(model.name).") }
        }
        if row.approved {
            Section("Connection") {
                if row.auth == "oauth" && model.supports("login") {
                    Button(row.borrowed == true ? "Request sign-in transfer" : "Sign in on \(model.name)") {
                        review(row, "login")
                    }
                } else if row.requiresAuth {
                    Text("Enter credentials in Settings → MCP on \(model.name). Model accounts are separate.")
                }
                if row.enabled && model.supports("test") {
                    Button("Test connection…") {
                        confirm = Confirmation(id: "Test \(target)", detail: "This may launch the approved command in your home folder.", destructive: false) {
                            model.submit(MCPRequest(op: "test", id: id, revision: row.revision))
                        }
                    }
                }
                if row.enabled && model.supports("reconnect") {
                    Button("Reconnect…") {
                        confirm = Confirmation(id: "Reconnect \(target)", detail: "Closes idle sessions across agents and tests a fresh connection in your home folder. Try again later if a tool is running.", destructive: false) {
                            model.submit(MCPRequest(op: "reconnect", id: id, revision: row.revision))
                        }
                    }
                }
                if row.requiresAuth && row.signed == true && model.supports("forget") {
                    Button("Sign out…", role: .destructive) {
                        confirm = Confirmation(id: "Sign out of \(target)", detail: "Clears local credentials and stops commands with secrets. Borrowers lose approval. Issued grants may last until expiry.", destructive: true) {
                            model.change(row, enabled: nil)
                        }
                    }
                }
            }
            if let data = model.snapshot, model.supports("access") {
                NavigationLink("Agents, tools & workspaces") {
                    MCPAccessEditor(model: model, data: data, row: row)
                }
            }
            if !row.shared && model.supports("share") {
                Button("Request fleet sharing") { review(row, "share") }
            }
            if model.supports("remove") {
                Button("Remove server…", role: .destructive) {
                    confirm = Confirmation(id: "Remove \(target)", detail: reach + " Each computer applying the removal clears its saved credentials.", destructive: true) {
                        model.submit(MCPRequest(op: "remove", id: id, revision: row.revision))
                    }
                }
            }
        }
    }

    private func review(_ row: MCPServer, _ action: String) {
        model.submit(MCPRequest(op: "review", id: row.id, revision: row.revision, action: action))
    }
}
