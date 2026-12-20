import SheprdRemoteCore
import SwiftUI

/// The named presets under Suggested, then every other size the region
/// offers by tier, or what a search finds. Choosing one returns to the form.
struct ServerDeploySizePage: View {
    let deploy: ServerDeployModel
    let done: () -> Void
    @State private var query = ""

    var body: some View {
        let found = DropletSizing.search(deploy.availableSizes, query: query)
        List {
            ForEach(Self.sections(found), id: \.title) { section in
                Section {
                    ForEach(section.sizes) { size in
                        ServerDeployChoiceRow(
                            title: "\(size.preset?.title ?? size.slug) · \(deploy.price(of: size))",
                            detail: size.specs,
                            selected: deploy.selectedSizeSlug == size.slug
                        ) {
                            deploy.selectSize(size.slug)
                            done()
                        }
                    }
                } header: {
                    HStack(spacing: Tokens.Space.s) {
                        Text(section.title)
                        Text("\(section.sizes.count)").foregroundStyle(.tertiary).monospacedDigit()
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .overlay {
            if found.isEmpty {
                EmptyState(
                    symbol: "magnifyingglass",
                    title: "No Such Size",
                    message: "Try an amount, such as 16 vCPU or 64 GB."
                )
            }
        }
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "vCPU, GB, or name")
        .autocorrectionDisabled()
        .textInputAutocapitalization(.never)
        .navigationTitle("Size")
        .navigationBarTitleDisplayMode(.inline)
    }

    /// Presets first, then the rest by tier in the order they first appear.
    static func sections(_ sizes: [DropletSize]) -> [(title: String, sizes: [DropletSize])] {
        var sections: [(title: String, sizes: [DropletSize])] = []
        let presets = sizes.filter { $0.preset != nil }
        if !presets.isEmpty { sections.append(("Suggested", presets)) }
        for size in sizes where size.preset == nil {
            if let index = sections.firstIndex(where: { $0.title == size.tier }) {
                sections[index].sizes.append(size)
            } else {
                sections.append((size.tier, [size]))
            }
        }
        return sections
    }
}

/// Every region DigitalOcean offers; choosing one returns to the form.
struct ServerDeployRegionPage: View {
    let deploy: ServerDeployModel
    let done: () -> Void

    var body: some View {
        List(deploy.catalog.regions) { region in
            ServerDeployChoiceRow(title: region.name, detail: region.slug, selected: deploy.region == region.slug) {
                deploy.selectRegion(region.slug)
                done()
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("Region")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// A choice in a list: its title and detail, and a trailing checkmark
/// when it is the one chosen.
private struct ServerDeployChoiceRow: View {
    let title: String
    let detail: String
    let selected: Bool
    let choose: () -> Void

    var body: some View {
        Button(action: choose) {
            HStack(spacing: Tokens.Space.l) {
                VStack(alignment: .leading, spacing: Tokens.Space.xxs) {
                    Text(title).foregroundStyle(.primary)
                    Text(detail).font(.footnote).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                if selected {
                    Image(systemName: "checkmark").foregroundStyle(Color.accentColor).fontWeight(.semibold)
                }
            }
            .contentShape(.rect)
        }
        // The row's text in the list's own colors, not the button's tint.
        .tint(.primary)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The server's name and an optional domain of the person's own.
struct ServerDeployDetailsPage: View {
    @Bindable var deploy: ServerDeployModel
    @FocusState private var focus: Field?

    private enum Field { case name, domain }

    var body: some View {
        Form {
            Section("Server Name") {
                TextField("Server name", text: $deploy.serverName, prompt: Text(verbatim: "sheprd-server"))
                    .focused($focus, equals: .name)
                    .submitLabel(.next)
                    .onSubmit { focus = .domain }
                    .accessibilityIdentifier("server-deploy-name")
            }
            Section {
                TextField("Custom domain", text: $deploy.customDomain, prompt: Text(verbatim: "box.example.org"))
                    .keyboardType(.URL)
                    .focused($focus, equals: .domain)
                    .submitLabel(.done)
                    .accessibilityIdentifier("server-deploy-domain")
            } header: {
                Text("Custom Domain")
            } footer: {
                Text("Optional. Without a domain, the server gets an address of its own.")
            }
        }
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .navigationTitle("Name and Domain")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// A switch for each coding agent the server installs.
struct ServerDeployAgentsPage: View {
    let deploy: ServerDeployModel

    var body: some View {
        List {
            Section {
                ForEach(CodingAgentChoice.allCases) { agent in
                    Toggle(isOn: Binding(
                        get: { deploy.selectedAgents.contains(agent) },
                        set: { on in
                            if on { deploy.selectedAgents.insert(agent) } else { deploy.selectedAgents.remove(agent) }
                        }
                    )) {
                        Label {
                            Text(agent.label)
                        } icon: {
                            AgentIcon(agent: agent.rawValue)
                        }
                    }
                }
            } footer: {
                Text("Installed while the server sets up.")
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("Coding Agents")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// A DigitalOcean API token instead of signing in. A rejected token shows
/// why here; a saved one closes the page.
struct ServerDeployTokenPage: View {
    @Bindable var deploy: ServerDeployModel
    @Environment(\.openURL) private var openURL
    @FocusState private var focused: Bool

    private var canSave: Bool {
        !deploy.loadingCatalog && !deploy.token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        Form {
            if let error = deploy.accountErrorMessage {
                Section {
                    ServerDeployErrorBanner(title: "That Didn’t Work", message: error)
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                        .accessibilityIdentifier("server-deploy-token-error")
                }
            }
            Section {
                SecureField("API token", text: $deploy.token, prompt: Text(verbatim: "dop_v1_…"))
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .focused($focused)
                    .submitLabel(.done)
                    .onSubmit(save)
                    .accessibilityIdentifier("server-deploy-token")
            } header: {
                Text("DigitalOcean API Token")
            } footer: {
                Text("Saved in your iPhone Keychain. It needs read and write access.")
            }
            Section {
                Button(action: save) {
                    if deploy.loadingCatalog {
                        HStack(spacing: Tokens.Space.m) {
                            ProgressView()
                            Text("Checking the Token…")
                        }
                    } else {
                        Text("Save Token")
                    }
                }
                .disabled(!canSave)
                .accessibilityIdentifier("server-deploy-save-token")
                Button("Get a Token from DigitalOcean") { openURL(DigitalOceanConstants.tokensURL) }
            }
        }
        .navigationTitle("API Token")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { focused = true }
    }

    private func save() {
        guard canSave else { return }
        Task { await deploy.saveTokenAndRefresh() }
    }
}

/// Shown in the form before the server and setup options.
struct ServerDeploySecrets: View {
    let deploy: ServerDeployModel
    @Environment(AppModel.self) private var app

    var body: some View {
        let entries = app.vault.entries.filter(\.deployable)
        Section {
            if app.vault.phase == .loading {
                ProgressView()
            } else if app.vault.phase != .ready {
                Text("Check the vault in Settings before sending secrets.")
            } else if entries.isEmpty {
                Text("No secrets available for any computer.")
            } else {
                ForEach(entries) { entry in
                    Toggle(isOn: Binding(
                        get: { deploy.secrets.selected.contains(entry.id) },
                        set: { on in
                            if on { deploy.secrets.selected.insert(entry.id) }
                            else { deploy.secrets.selected.remove(entry.id) }
                        }
                    )) {
                        ServerDeployRow(title: entry.name, detail: "env", symbol: "key.fill", color: .accentColor)
                    }
                }
            }
        } header: {
            Text("Secrets")
        } footer: {
            Text("After pairing, approve once to send these to new agents on this computer.")
        }
        .task { await app.vault.load() }
        .vaultShielded()
    }
}
