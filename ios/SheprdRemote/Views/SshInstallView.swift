import SheprdFleetLog
import SheprdRemoteCore
import SwiftUI

enum SshInstallPage: Hashable {
    case auth
    case agents
    case knownHosts
    case log
}

/// Native SSH installer sheet: discovers local `_ssh._tcp` hosts or accepts
/// `user@host[:port]`, verifies the server's SHA-256 host key (TOFU), installs
/// `herdr-core` + `sheprd-remote-control` + `sheprd-acp` without root, and
/// auto-pairs this iPhone over the authenticated SSH channel.
struct SshInstallView: View {
    @Environment(AppModel.self) private var appModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var path: [SshInstallPage] = []
    @State private var discovery = SshHostDiscovery()

    private var installer: SshInstallModel { appModel.sshInstall }

    var body: some View {
        NavigationStack(path: $path) {
            ScrollViewReader { proxy in
                SshInstallForm(
                    installer: installer,
                    discovery: discovery,
                    trustHostKey: { installer.trustPendingHostKey(into: appModel) },
                    replaceHostKey: { installer.replaceChangedHostKey(into: appModel) },
                    openLog: { path.append(.log) }
                )
                .onChange(of: installer.isInstalling) { _, active in
                    if active { scrollToTop(proxy) }
                }
                .onChange(of: installer.pendingTrust != nil) { _, shown in
                    if shown { scrollToTop(proxy) }
                }
                .onChange(of: installer.hostKeyMismatch != nil) { _, shown in
                    if shown { scrollToTop(proxy) }
                }
                .onChange(of: installer.completedComputerName) { _, name in
                    if name != nil { scrollToTop(proxy) }
                }
                .onChange(of: installer.errorMessage) { _, err in
                    if err != nil { scrollToTop(proxy) }
                }
            }
            .safeAreaBar(edge: .bottom) {
                actionBar
            }
            .navigationTitle("Install on SSH Host")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(installer.isInstalling ? "Hide" : "Close") { dismiss() }
                }
            }
            .navigationDestination(for: SshInstallPage.self) { page in
                switch page {
                case .auth: SshInstallAuthPage(installer: installer)
                case .agents: SshInstallAgentsPage(installer: installer)
                case .knownHosts: SshKnownHostsPage(installer: installer)
                case .log: SshInstallLogPage(lines: installer.snapshot?.logTail ?? [])
                }
            }
        }
        .task {
            installer.loadSavedStateIfNeeded()
            discovery.start()
        }
        .onDisappear {
            discovery.stop()
            if installer.isInstalling { appModel.pendingTab = .workspaces }
        }
    }

    @ViewBuilder
    private var actionBar: some View {
        if !installer.isInstalling && installer.pendingTrust == nil && installer.hostKeyMismatch == nil {
            VStack(spacing: Tokens.Space.xs) {
                if installer.completedComputerName != nil {
                    Button {
                        appModel.pendingTab = .workspaces
                        dismiss()
                    } label: {
                        Text("Open Workspaces").frame(maxWidth: .infinity)
                    }
                    .buttonKind(.prominent)
                    Button("Install on Another Host") { installer.startAnother() }
                        .buttonKind(.quiet)
                } else {
                    Button {
                        installer.beginInstall(into: appModel)
                    } label: {
                        Label("Install & Pair", systemImage: "terminal.fill").frame(maxWidth: .infinity)
                    }
                    .buttonKind(.prominent)
                    .disabled(!installer.canStart)
                    .accessibilityIdentifier("ssh-install-button")
                }
            }
            .controlSize(.large)
            .padding(.horizontal, Tokens.Space.xl)
            .padding(.vertical, Tokens.Space.m)
            .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        }
    }

    private func scrollToTop(_ proxy: ScrollViewProxy) {
        withAnimation(reduceMotion ? nil : .snappy) {
            proxy.scrollTo(SshInstallForm.top, anchor: .top)
        }
    }
}

private struct SshInstallForm: View {
    static let top = "ssh-top"

    let installer: SshInstallModel
    let discovery: SshHostDiscovery
    let trustHostKey: () -> Void
    let replaceHostKey: () -> Void
    let openLog: () -> Void

    var body: some View {
        @Bindable var installer = installer
        List {
            Text("Install Sheprd on any Linux or macOS host over SSH with no root required, then auto-pair this iPhone.")
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 0, leading: Tokens.Space.xl, bottom: 0, trailing: Tokens.Space.xl))
                .id(Self.top)

            SshInstallStatus(
                installer: installer,
                trustHostKey: trustHostKey,
                replaceHostKey: replaceHostKey,
                openLog: openLog
            )

            if !installer.isInstalling {
                targetSection
                authAndSetupSection
            }
        }
        .listStyle(.insetGrouped)
    }

    private var targetSection: some View {
        @Bindable var installer = installer
        return Section {
            TextField("user@host or user@host:2222", text: $installer.targetText)
                .textContentType(.URL)
                .keyboardType(.URL)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .accessibilityIdentifier("ssh-target-field")

            if !discovery.hosts.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: Tokens.Space.s) {
                        ForEach(discovery.hosts) { host in
                            Button {
                                installer.applyDiscoveredHost(host)
                            } label: {
                                Label(host.name, systemImage: "bonjour")
                                    .font(.caption.weight(.medium))
                                    .padding(.horizontal, Tokens.Space.m)
                                    .padding(.vertical, Tokens.Space.xs)
                                    .background(Color(.tertiarySystemGroupedBackground), in: .capsule)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.vertical, Tokens.Space.xxs)
                }
            }

            if !installer.recentHosts.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: Tokens.Space.s) {
                        ForEach(installer.recentHosts, id: \.self) { recent in
                            Button {
                                installer.targetText = recent
                            } label: {
                                Text(recent)
                                    .font(.caption.monospaced())
                                    .padding(.horizontal, Tokens.Space.m)
                                    .padding(.vertical, Tokens.Space.xs)
                                    .background(Color(.tertiarySystemGroupedBackground), in: .capsule)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.vertical, Tokens.Space.xxs)
                }
            }
        } header: {
            Text("SSH Host")
        } footer: {
            Text("Supports hostnames, LAN or Tailscale IPs, IPv6, and custom ports.")
        }
    }

    private var authAndSetupSection: some View {
        @Bindable var installer = installer
        return Section("Credentials & Setup") {
            NavigationLink(value: SshInstallPage.auth) {
                ServerDeployRow(
                    title: "Authentication",
                    detail: authSummary,
                    symbol: "key.fill",
                    color: .orange
                )
            }
            .accessibilityIdentifier("ssh-auth-row")

            Toggle(isOn: $installer.enableRelays) {
                ServerDeployRow(
                    title: "Reach Over Relays",
                    detail: "Connect from any network, not just LAN",
                    symbol: "antenna.radiowaves.left.and.right",
                    color: .teal
                )
            }

            NavigationLink(value: SshInstallPage.agents) {
                ServerDeployRow(
                    title: "Coding Agents",
                    detail: agentsSummary,
                    symbol: "terminal.fill",
                    color: .gray
                )
            }

            if !installer.knownHosts.isEmpty {
                NavigationLink(value: SshInstallPage.knownHosts) {
                    ServerDeployRow(
                        title: "Trusted Host Keys",
                        detail: "\(installer.knownHosts.count) pinned",
                        symbol: "shield.fill",
                        color: .blue
                    )
                }
            }

            if let tail = installer.snapshot?.logTail, !tail.isEmpty {
                NavigationLink(value: SshInstallPage.log) {
                    ServerDeployRow(
                        title: "Last Install Log",
                        detail: "\(tail.count) lines",
                        symbol: "doc.text.fill",
                        color: .secondary
                    )
                }
            }
        }
    }

    private var authSummary: String {
        switch installer.authChoice {
        case .privateKey:
            if !installer.pastedPrivateKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return "Pasted SSH key"
            }
            if let meta = installer.savedKeyMeta {
                return "Keychain \(meta.algorithm)"
            }
            return "Tap to generate or import key"
        case .password:
            return installer.password.isEmpty ? "Password (not entered)" : "Password (in memory)"
        }
    }

    private var agentsSummary: String {
        let picked = CodingAgentChoice.allCases
            .filter { installer.selectedAgents.contains($0) }
            .map(\.label)
        return picked.isEmpty ? "Keep existing only" : picked.joined(separator: ", ")
    }
}
