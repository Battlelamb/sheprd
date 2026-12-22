import SwiftUI

@main
struct HostSharingApp: App {
    @StateObject private var sharing = Sharing()
    var body: some Scene {
        Window("Share this Mac", id: "host-sharing") {
            SharingView(model: sharing)
                .task { await sharing.restoreKeys() }
                .onDisappear { sharing.stop() }
        }
        .windowResizability(.contentSize)
    }
}

struct SharingView: View {
    @ObservedObject var model: Sharing
    @State private var label = ""
    @State private var approval = Grant.Approval.ask
    @State private var control = false
    @State private var confirming = false
    private var name: String { label.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Image(systemName: "macwindow.on.rectangle").font(.title)
                VStack(alignment: .leading) {
                    Text("Share this Mac").font(.title2.bold())
                    Text(model.status).foregroundStyle(model.policy.running ? Color.red : Color.secondary)
                }
                Spacer()
                if model.busy || !model.revoking.isEmpty { ProgressView().controlSize(.small) }
                if !model.loaded && !model.busy {
                    Button("Retry") { Task { await model.restoreKeys() } }
                }
                if model.policy.running || (model.busy && model.loaded) {
                    Button("Stop sharing", role: .destructive) { model.stop() }
                        .keyboardShortcut(.cancelAction)
                }
            }
            Divider()
            if !model.policy.running {
                Text("Only give a key to an agent you trust. Control lets it operate any app, including Terminal, with your account.")
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Picker("Approve and watch", selection: $model.selectedPhone) {
                        Text("This Mac only").tag("")
                        ForEach(model.phones) { phone in
                            Text("\(phone.name) · \(phone.id.prefix(8))").tag(phone.id)
                        }
                    }
                    Button(model.phones.isEmpty ? "Find phones" : "Refresh") { model.loadPhones() }
                }.disabled(model.busy || !model.loaded)
                TextField("Agent name", text: $label).textFieldStyle(.roundedBorder)
                    .disabled(model.busy || model.key != nil)
                Picker("Approval", selection: $approval) {
                    ForEach(Grant.Approval.allCases, id: \.self) { option in
                        Text(option.rawValue).tag(option)
                    }
                }.pickerStyle(.segmented).disabled(model.busy || model.key != nil)
                if approval == .permanent {
                    Label("This key stays valid until revoked. While sharing is on, this agent can reconnect without asking, with no time limit.", systemImage: "infinity")
                        .font(.callout).fixedSize(horizontal: false, vertical: true)
                }
                Picker("Access", selection: $control) {
                    Text("View main display").tag(false)
                    Text("View and control").tag(true)
                }.pickerStyle(.segmented).disabled(model.busy || model.key != nil)
                if model.key != nil {
                    Text("Paste this key into the agent’s private MCP settings. Done clears the copied key.")
                        .font(.callout).fixedSize(horizontal: false, vertical: true)
                    Button(model.copiedAt == nil ? "Copy key" : "Copy key again") { model.copyKey() }
                    Button("Done") {
                        model.dismissKey()
                        label = ""
                        approval = .ask
                        control = false
                    }
                } else {
                    Button("Create agent key") { model.create(label: name, approval: approval, control: control) }
                        .disabled(!model.loaded || model.busy || !model.revoking.isEmpty || !Grant.validLabel(name) ||
                                  model.policy.grants.count >= 8 ||
                                  model.policy.grants.values.contains { $0.label == name })
                }
            }
            if model.policy.running, let phone = model.phones.first(where: { $0.id == model.selectedPhone }) {
                Label("\(phone.name) can approve, watch and stop sharing", systemImage: "iphone")
                    .font(.callout)
            }
            if let who = model.policy.pending, let grant = model.policy.grants[who.token] {
                GroupBox {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Allow \(grant.label) to \(grant.control ? "view and control" : "view") this Mac?")
                            .font(.headline)
                        Text("Session \(who.session.prefix(8)) · Expires in one minute").foregroundStyle(.secondary)
                        HStack {
                            Button("Deny and revoke") { model.decide(who, allow: false) }
                            Spacer()
                            Button("Allow this session") { model.decide(who, allow: true) }
                                .buttonStyle(.borderedProminent)
                        }
                    }.padding(6)
                }
            }
            if model.policy.grants.count > 3 {
                ScrollView { grantRows.padding(.trailing, 12) }.frame(height: 148)
            } else if !model.policy.grants.isEmpty {
                grantRows
            }
            Divider()
            HStack {
                Text("https://127.0.0.1:7476/mcp")
                    .font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                Spacer()
                if !model.policy.running {
                    Button("Copy certificate") { model.copyCertificate() }
                        .disabled(!model.loaded || model.busy || model.key != nil)
                }
            }
            Text("Trust this certificate in the MCP client before sending a key. Use a private tunnel for remote access.")
                .font(.callout).fixedSize(horizontal: false, vertical: true)
            Text("Accessibility is required to detect local typing, even for viewing. Local takeover, locking the Mac or closing this window stops sharing. Temporary keys expire after one hour. Saved keys work again when you restart sharing.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if !model.policy.running {
                HStack {
                    Spacer()
                    Button("Start sharing…") { confirming = true }
                        .disabled(!model.loaded || model.busy || !model.revoking.isEmpty || model.key != nil || model.policy.grants.isEmpty)
                        .buttonStyle(.borderedProminent)
                }
            }
        }
        .padding(24).frame(width: 500)
        .alert(model.policy.hasSaved ? "Share your Mac without a time limit?" : "Share your Mac for up to one hour?", isPresented: $confirming) {
            Button("Cancel", role: .cancel) {}
            Button("Start sharing") { model.start() }
        } message: {
            if model.policy.hasSaved {
                Text("Agents marked Until revoked can access this Mac whenever sharing is on. Stop disconnects everyone. Revoke permanently disables a key.")
            } else {
                Text("Trusted agents can connect without another prompt. Use the red menu bar control to stop at any time.")
            }
        }
    }

    private var grantRows: some View {
        VStack(spacing: 12) {
            ForEach(model.policy.grants.values.sorted(by: { $0.label < $1.label })) { grant in
                HStack {
                    VStack(alignment: .leading) {
                        Text(grant.label).bold().lineLimit(1).help(grant.label)
                        Text(grant.approval.rawValue + (grant.control ? " · Control" : " · View only"))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Revoke", role: .destructive) { model.revoke(grant.id) }.disabled(model.busy || model.key != nil)
                }
            }
        }
    }
}
