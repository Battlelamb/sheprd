import SwiftUI
import Foundation

struct MCPDiscover: View {
    let model: MCPModel
    let data: MCPOverview
    @State private var query = ""
    @State private var availableOnly = false
    @State private var selected: Set<String> = []
    @State private var source = "All"
    @State private var access = MCPAccess()
    var body: some View {
        Section("Recommended") {
            TextField("Search catalogue", text: $query)
            Toggle("Hide installed", isOn: $availableOnly)
            ForEach(data.catalogue, id: \.name) { item in
                let installed = data.servers.first { $0.id == item.installed }
                if (query.isEmpty || item.name.localizedCaseInsensitiveContains(query) || item.url.localizedCaseInsensitiveContains(query))
                    && (!availableOnly || installed == nil) {
                    if let installed {
                        NavigationLink("\(item.name) · Added") { MCPDetail(model: model, id: installed.id) }
                    } else if model.supports("add") {
                        NavigationLink("\(item.name) · OAuth") {
                            MCPSetup(model: model, data: data, form: MCPForm(name: item.name.lowercased(), target: item.url))
                        }
                    }
                }
            }
        }
        if model.supports("add") {
            Section("Add your own") {
                NavigationLink("From URL") { MCPSetup(model: model, data: data, form: MCPForm()) }
                NavigationLink("From command") { MCPSetup(model: model, data: data, form: MCPForm(command: true)) }
                NavigationLink("Paste configuration") { MCPSetup(model: model, data: data, form: MCPForm(pasting: true)) }
            }
        }
        if model.supports("import") {
            Section {
                Button("Find Claude and Codex servers") { selected.removeAll(); model.discover() }
                if let candidates = model.candidates {
                    if candidates.isEmpty { Text("No compatible entries found") }
                    Picker("From", selection: $source) {
                        ForEach(["All", "Claude", "Codex"], id: \.self) { Text($0) }
                    }
                    ForEach(candidates.filter { source == "All" || $0.source == source }) { item in
                        Toggle("\(item.name) · \(item.source) · \(item.command ? "Command" : "HTTP")",
                               isOn: membership($selected, item.id))
                    }
                    if !selected.isEmpty { Text("\(selected.count) selected across sources") }
                }
            } footer: {
                Text("Import up to eight at a time. Entries with headers or environment values are skipped. Original files stay unchanged. Check for duplicates after testing.")
            }.disabled(model.locked)
            if !selected.isEmpty {
                MCPAccessFields(data: data, access: $access, tools: [])
                Button("Request review of \(selected.count) servers") {
                    model.submit(MCPRequest(op: "import", agents: access.agentList,
                        tools: access.toolList, ids: selected.sorted(), policy: access.resolved(data)))
                }.disabled(model.locked || selected.count > 8 || !access.valid)
            }
        }
    }
}

private func membership(_ set: Binding<Set<String>>, _ key: String) -> Binding<Bool> {
    Binding(get: { set.wrappedValue.contains(key) }, set: { value in
        if value { set.wrappedValue.insert(key) } else { set.wrappedValue.remove(key) }
    })
}

struct MCPForm {
    var name = ""
    var target = ""
    var command = false
    var pasting = false
    var args = "[]"
    var secretNames = ""
    var chatFolder = false
    var auth = "oauth"
    var header = ""
    var clientID = ""
    var redacted = false

    enum Invalid: Error { case configuration }

    // Never store or send the original document or copy credential fields.
    static func parse(_ raw: String) throws -> Self {
        guard raw.utf8.count <= 32768,
              let json = try JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any],
              let entries = (json["mcpServers"] ?? json["mcp_servers"]) as? [String: Any],
              entries.count == 1, let (name, value) = entries.first, let item = value as? [String: Any],
              (item["url"] == nil) != (item["command"] == nil),
              let target = (item["url"] ?? item["command"]) as? String else { throw Invalid.configuration }
        var form = MCPForm(name: name, target: target, command: item["command"] != nil)
        if let args = item["args"] {
            guard form.command, let values = args as? [String] else { throw Invalid.configuration }
            form.args = String(decoding: try JSONEncoder().encode(values), as: UTF8.self)
        }
        form.redacted = !Set(item.keys).isSubset(of: ["command", "url", "args"])
        _ = try form.server()
        return form
    }

    func server() throws -> MCPDraft {
        guard !target.isEmpty, name.range(of: "^[a-zA-Z0-9_-]{1,64}$", options: .regularExpression) != nil,
              !name.contains("__"), !name.hasSuffix("_") else { throw Invalid.configuration }
        var result = MCPDraft(name: name)
        if command {
            result.auth = "none"
            result.command = target
            result.args = try JSONDecoder().decode([String].self, from: Data(args.utf8))
            result.workspace = chatFolder
            result.secret_env = secretNames.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
        } else {
            guard let parts = URLComponents(string: target), let host = parts.host, !host.isEmpty,
                  parts.scheme == "https" || (parts.scheme == "http" && ["localhost","127.0.0.1","[::1]"].contains(host)),
                  parts.user == nil, parts.password == nil, parts.query == nil, parts.fragment == nil,
                  auth != "header" || header.lowercased().hasPrefix("x-") else { throw Invalid.configuration }
            result.url = target
            result.auth = auth
            if auth == "header" { result.header = header }
            if auth == "oauth" && !clientID.isEmpty { result.client_id = clientID }
        }
        let identifiers = result.secret_env + [result.header].compactMap { $0 }
        guard identifiers.allSatisfy({ $0.range(of: "^[A-Za-z0-9_-]{1,64}$", options: .regularExpression) != nil }),
              result.args.count <= 128, result.secret_env.count <= 64,
              result.secret_env.isEmpty || target.hasPrefix("/") ||
                target.range(of: #"^[a-zA-Z]:[\\/]"#, options: .regularExpression) != nil
        else { throw Invalid.configuration }
        for value in [target, clientID] + result.args {
            guard value.utf8.count <= 2048, value.rangeOfCharacter(from: .controlCharacters) == nil
            else { throw Invalid.configuration }
            guard !["bearer ", "authorization:", "--token", "--api-key", "--password", "secret=", "token=", "api_key=", "password="]
                .contains(where: { value.lowercased().contains($0) }) else { throw Invalid.configuration }
        }
        return result
    }
}

private struct MCPSetup: View {
    let model: MCPModel
    let data: MCPOverview
    @Environment(\.dismiss) private var dismiss
    @State var form: MCPForm
    @State private var access = MCPAccess()
    @State private var issue: String?
    @State private var confirm = false
    var body: some View {
        Form {
            MCPFeedback(model: model)
            if let issue { Text(issue).foregroundStyle(.red) }
            if form.pasting {
                Section("One server in mcpServers or mcp_servers JSON") {
                    PasteButton(payloadType: String.self) { values in
                        guard let text = values.first, let parsed = try? MCPForm.parse(text) else {
                            issue = "Invalid or sensitive configuration. Paste one public endpoint or a command with non-secret arguments."
                            return
                        }
                        form = parsed
                        issue = nil
                    }
                }
            } else {
                if form.redacted { Text("Only the target, name and arguments were kept. Re-enter authentication on the computer.") }
                Section(form.command ? "Local command" : "Streamable HTTP") {
                    TextField("Server name", text: $form.name)
                    TextField(form.command ? "Executable" : "HTTPS URL", text: $form.target)
                    if form.command {
                        TextField("Arguments as a JSON array", text: $form.args, axis: .vertical)
                        TextField("Secret variable names, comma separated", text: $form.secretNames)
                        Toggle("Run in chat folder", isOn: $form.chatFolder)
                        Text("Use an absolute executable path when passing secrets. Review arguments and the folder locally.")
                    } else {
                        Picker("Authentication", selection: $form.auth) {
                            Text("OAuth").tag("oauth")
                            Text("Bearer token").tag("bearer")
                            Text("Custom header").tag("header")
                            Text("None").tag("none")
                        }
                        if form.auth == "header" { TextField("X- header name only", text: $form.header) }
                        if form.auth == "oauth" { TextField("Public client ID, optional", text: $form.clientID) }
                    }
                }.autocorrectionDisabled().textInputAutocapitalization(.never)
                Text("Never include secrets in a target or arguments. Enter values only on \(model.name).")
                MCPAccessFields(data: data, access: $access, tools: [])
                Button("Review server…") { confirm = true }
                    .disabled(model.locked || !access.valid)
                    .confirmationDialog("Add \(form.name) on \(model.name)?", isPresented: $confirm) {
                        Button("Send for computer approval") { submit() }
                    } message: { Text("Check the non-secret target and arguments. Approval enables the server locally.") }
            }
        }.navigationTitle("Add server")
        .onChange(of: model.rows.map(\.name)) { before, after in
            if !before.contains(form.name), after.contains(form.name) { dismiss() }
        }
    }

    private func submit() {
        guard var server = try? form.server() else {
            issue = "Check the server name, public URL or executable, arguments and authentication."
            return
        }
        issue = nil
        server.agents = access.agentList
        server.tools = access.toolList
        model.submit(MCPRequest(op: "add", policy: access.resolved(data), server: server))
    }
}

private struct MCPAccess {
    var allAgents = true
    var agents: Set<String> = []
    var allTools = true
    var tools: Set<String> = []
    var extra = ""
    var policy = MCPPolicy()
    var agentList: [String] { allAgents ? [] : agents.sorted() }
    var toolList: [String] {
        allTools ? [] : tools.union(extra.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }).sorted()
    }
    var valid: Bool { (allAgents || !agents.isEmpty) && (allTools || !toolList.isEmpty) }

    func resolved(_ data: MCPOverview) -> MCPPolicy {
        var result = policy
        for id in data.folders.keys { result.folders[id] = policy.folders[id] ?? policy.future }
        return result
    }
}

private struct MCPAccessFields: View {
    let data: MCPOverview
    @Binding var access: MCPAccess
    let tools: [String]
    var body: some View {
        Section("Agents") {
            Toggle("All compatible agents", isOn: $access.allAgents)
            if !access.allAgents {
                ForEach(Set(data.agents.keys).union(access.agents).sorted(), id: \.self) { id in
                    Toggle(data.agents[id] ?? id, isOn: membership($access.agents, id))
                }
            }
            Text("Native Pi is unsupported. ACP support depends on the adapter.")
        }
        Section("Tools") {
            Toggle("All tools", isOn: $access.allTools)
            if !access.allTools {
                ForEach(tools, id: \.self) { name in Toggle(name, isOn: membership($access.tools, name)) }
                TextField("Other tool names, comma separated", text: $access.extra)
                    .autocorrectionDisabled().textInputAutocapitalization(.never)
            }
        }
        Section("Workspace folders on this computer") {
            ForEach(data.folders.keys.sorted(), id: \.self) { id in
                Toggle(data.folders[id] ?? id, isOn: Binding(get: {
                    access.policy.folders[id] ?? access.policy.future
                }, set: { access.policy.folders[id] = $0 }))
            }
            Toggle("Allow other and future folders", isOn: Binding(get: { access.policy.future }, set: { value in
                access.policy = access.resolved(data)
                access.policy.future = value
            }))
            Toggle("Share server process across agents", isOn: Binding(get: {
                !access.policy.separate
            }, set: { access.policy.separate = !$0 }))
            Text("Chats in the same working folder share a rule. Process reuse is separate from folder access.")
        }
    }
}

struct MCPAccessEditor: View {
    let model: MCPModel
    let data: MCPOverview
    let row: MCPServer
    @State private var access: MCPAccess
    @State private var originalRevision: String?
    @State private var confirm = false
    init(model: MCPModel, data: MCPOverview, row: MCPServer) {
        self.model = model
        self.data = data
        self.row = row
        _originalRevision = State(initialValue: row.revision)
        let agents = Set(row.agents ?? [])
        let tools = Set(row.tools ?? [])
        _access = State(initialValue: MCPAccess(allAgents: agents.isEmpty, agents: agents,
            allTools: tools.isEmpty, tools: tools, policy: row.policy ?? MCPPolicy()))
    }

    var body: some View {
        Form {
            MCPFeedback(model: model)
            MCPAccessFields(data: data, access: $access, tools: known)
            Text("New and restored chats use the saved rules. Connected clients can refresh tools. Start a new chat or switch agents if the gateway was absent.")
            let changed = model.rows.first(where: { $0.id == row.id })?.revision != originalRevision
            if changed { Text("Settings changed. Reopen this page to review current access.") }
            Button("Review changes…") { confirm = true }
                .disabled(model.locked || !access.valid || changed)
                .confirmationDialog("Save access for \(row.name) on \(model.name)?", isPresented: $confirm) {
                    Button("Save access") {
                        model.submit(MCPRequest(op: "access", id: row.id, revision: originalRevision,
                            agents: access.agentList, tools: access.toolList, policy: access.resolved(data)))
                    }
                } message: {
                    Text("Broader access requires computer review. Shared agent and tool filters can sync across the fleet.")
                }
        }.navigationTitle("Access")
    }

    private var known: [String] {
        let prefix = row.name + "__"
        let names = data.inventory.filter { $0.revision == row.revision }.flatMap(\.tools)
            .filter { $0.hasPrefix(prefix) }.map { String($0.dropFirst(prefix.count)) }
        return Set(names).union(row.tools ?? []).sorted()
    }
}
