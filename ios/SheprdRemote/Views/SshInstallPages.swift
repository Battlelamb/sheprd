import SheprdRemoteCore
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Subpage for choosing SSH key (generate in Keychain, import from Files, or paste)
/// vs in-memory-only password authentication.
struct SshInstallAuthPage: View {
    let installer: SshInstallModel
    @State private var importingFile = false
    @State private var copiedPublicKey = false

    var body: some View {
        @Bindable var installer = installer
        List {
            Section {
                Picker("Method", selection: $installer.authChoice) {
                    ForEach(SshAuthChoice.allCases) { choice in
                        Text(choice.label).tag(choice)
                    }
                }
                .pickerStyle(.segmented)
            }

            switch installer.authChoice {
            case .privateKey:
                savedKeySection
                importOrPasteSection
            case .password:
                Section {
                    SecureField("SSH Password", text: $installer.password)
                        .textContentType(.password)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                } header: {
                    Text("Password")
                } footer: {
                    Text("Kept in memory only for this connection and never written to disk.")
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("Authentication")
        .navigationBarTitleDisplayMode(.inline)
        .fileImporter(
            isPresented: $importingFile,
            allowedContentTypes: [.data, .plainText, .item],
            allowsMultipleSelection: false
        ) { result in
            guard case let .success(urls) = result, let url = urls.first else { return }
            let access = url.startAccessingSecurityScopedResource()
            defer { if access { url.stopAccessingSecurityScopedResource() } }
            if let data = try? Data(contentsOf: url), let text = String(data: data, encoding: .utf8) {
                installer.pastedPrivateKey = text
                installer.saveImportedKey(text, passphrase: installer.keyPassphrase)
            }
        }
    }

    @ViewBuilder
    private var savedKeySection: some View {
        if let meta = installer.savedKeyMeta {
            Section {
                VStack(alignment: .leading, spacing: Tokens.Space.xs) {
                    Label("Keychain SSH Key (\(meta.algorithm))", systemImage: "key.fill")
                        .font(.subheadline.weight(.semibold))
                    Text(meta.fingerprintSha256)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                }
                .padding(.vertical, Tokens.Space.xxs)

                Button {
                    UIPasteboard.general.string = meta.publicKeyOpenssh
                    copiedPublicKey = true
                } label: {
                    Label(copiedPublicKey ? "Copied Public Key" : "Copy Public Key", systemImage: copiedPublicKey ? "checkmark" : "doc.on.doc")
                }

                Button {
                    let cmd = "mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '\(meta.publicKeyOpenssh)' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys"
                    UIPasteboard.general.string = cmd
                } label: {
                    Label("Copy authorized_keys Command", systemImage: "terminal")
                }

                Button("Remove Saved Key", role: .destructive) {
                    installer.forgetSavedKey()
                    copiedPublicKey = false
                }
            } header: {
                Text("Saved Key")
            } footer: {
                Text("Add the public key to ~/.ssh/authorized_keys on any host you want to install Sheprd on.")
            }
        } else {
            Section {
                Button {
                    installer.generateSavedKey()
                    copiedPublicKey = false
                } label: {
                    Label("Generate Ed25519 Key in Keychain", systemImage: "key.badge.plus")
                }
            } header: {
                Text("Create a Key")
            } footer: {
                Text("Generates an Ed25519 private key stored only in this device's Keychain.")
            }
        }
    }

    private var importOrPasteSection: some View {
        @Bindable var installer = installer
        return Section {
            Button {
                importingFile = true
            } label: {
                Label("Import Private Key from Files", systemImage: "folder")
            }
            TextEditor(text: $installer.pastedPrivateKey)
                .font(.caption.monospaced())
                .frame(minHeight: 96)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .overlay(alignment: .topLeading) {
                    if installer.pastedPrivateKey.isEmpty {
                        Text("Or paste -----BEGIN OPENSSH PRIVATE KEY-----…")
                            .font(.caption.monospaced())
                            .foregroundStyle(.tertiary)
                            .padding(.top, 8)
                            .padding(.leading, 4)
                            .allowsHitTesting(false)
                    }
                }
            SecureField("Key passphrase (optional)", text: $installer.keyPassphrase)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
            if !installer.pastedPrivateKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Button("Save Key to Keychain") {
                    installer.saveImportedKey(installer.pastedPrivateKey, passphrase: installer.keyPassphrase)
                }
            }
        } header: {
            Text("Import or Paste Key")
        } footer: {
            Text("Supports Ed25519, ECDSA, and RSA OpenSSH/PEM private keys. Passphrases stay in memory only.")
        }
    }
}

/// Optional coding agents picker (reuses `CodingAgentChoice` from ServerDeploy).
struct SshInstallAgentsPage: View {
    let installer: SshInstallModel

    var body: some View {
        List {
            Section {
                ForEach(CodingAgentChoice.allCases) { agent in
                    Toggle(isOn: Binding(
                        get: { installer.selectedAgents.contains(agent) },
                        set: { on in
                            if on { installer.selectedAgents.insert(agent) } else { installer.selectedAgents.remove(agent) }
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
                Text("Agents already installed on the host are left untouched.")
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("Coding Agents")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Pinned SSH host keys management page.
struct SshKnownHostsPage: View {
    let installer: SshInstallModel

    var body: some View {
        let entries = installer.knownHosts.sorted { $0.key < $1.key }
        List {
            if entries.isEmpty {
                ContentUnavailableView(
                    "No Pinned Host Keys",
                    systemImage: "shield",
                    description: Text("Host keys are pinned automatically after you verify them on first connection.")
                )
            } else {
                Section {
                    ForEach(entries, id: \.key) { hostID, info in
                        VStack(alignment: .leading, spacing: Tokens.Space.xxs) {
                            Text(hostID).font(.subheadline.weight(.semibold))
                            Text("\(info.algorithm) · \(info.fingerprintSha256)")
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                        }
                        .swipeActions {
                            Button("Forget", role: .destructive) {
                                installer.forgetHostKey(for: hostID)
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("Trusted Host Keys")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Bounded streaming output log viewer for troubleshooting SSH installs.
struct SshInstallLogPage: View {
    let lines: [String]

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 4) {
                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                    Text(line)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding()
        }
        .navigationTitle("Install Log")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button("Copy") {
                    UIPasteboard.general.string = lines.joined(separator: "\n")
                }
            }
        }
    }
}
