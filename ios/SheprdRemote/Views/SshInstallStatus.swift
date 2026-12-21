import SheprdFleetLog
import SheprdRemoteCore
import SwiftUI

/// Live progress, TOFU host-key confirmation, MITM mismatch warning, completion,
/// and error banners at the top of the SSH Install sheet.
struct SshInstallStatus: View {
    let installer: SshInstallModel
    let trustHostKey: () -> Void
    let replaceHostKey: () -> Void
    let openLog: () -> Void

    @ScaledMetric(relativeTo: .subheadline) private var mark = Tokens.Icon.sm

    var body: some View {
        if let error = installer.errorMessage {
            banner(id: "ssh-install-error") {
                ServerDeployErrorBanner(title: "SSH Install Failed", message: error)
            }
        }
        if let name = installer.completedComputerName {
            banner(id: "ssh-install-completed") {
                BannerCard(
                    symbol: "checkmark.circle.fill",
                    tint: Home.AgentStatus.idle.color,
                    title: "\(name) Is Ready",
                    message: installer.completedUsedRelay
                        ? "Installed Sheprd and paired over direct HTTPS and encrypted relay."
                        : "Installed Sheprd and paired over your network."
                )
            }
        }
        if let pending = installer.pendingTrust {
            trustSection(pending)
        }
        if let mismatch = installer.hostKeyMismatch {
            mismatchSection(mismatch)
        }
        if installer.probingHostKey {
            Section("Connecting") {
                HStack(spacing: Tokens.Space.m) {
                    WorkingOrbit().frame(width: mark, height: mark)
                    Text("Checking SSH host key fingerprint…")
                        .font(.subheadline)
                }
                Button("Cancel", role: .destructive) { installer.cancelInstall() }
            }
        } else if let snap = installer.snapshot, installer.isInstalling {
            progressSection(snap)
        } else if installer.startingInstall {
            Section("Starting") {
                HStack(spacing: Tokens.Space.m) {
                    WorkingOrbit().frame(width: mark, height: mark)
                    Text("Preparing SSH installation…")
                        .font(.subheadline)
                }
                Button("Cancel", role: .destructive) { installer.cancelInstall() }
            }
        }
    }

    private func trustSection(_ pending: PendingHostKeyTrust) -> some View {
        Section("Verify Host Key") {
            VStack(alignment: .leading, spacing: Tokens.Space.m) {
                Label("First time connecting to \(pending.target.hostKeyID)", systemImage: "shield.lefthalf.filled")
                    .font(.headline)
                Text("Confirm this \(pending.hostKey.algorithm) fingerprint matches the server before authenticating. Sheprd will pin it to block future changes.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                Text(pending.hostKey.fingerprintSha256)
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .padding(Tokens.Space.m)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(.tertiarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: Tokens.Radius.xs))
            }
            .padding(.vertical, Tokens.Space.xs)
            Button("Trust & Install", action: trustHostKey)
                .fontWeight(.semibold)
            Button("Cancel", role: .cancel) { installer.dismissTrustPrompt() }
        }
    }

    private func mismatchSection(_ mismatch: HostKeyMismatchAlert) -> some View {
        Section("Host Key Changed") {
            VStack(alignment: .leading, spacing: Tokens.Space.m) {
                Label("Possible Man-in-the-Middle Warning", systemImage: "exclamationmark.octagon.fill")
                    .font(.headline)
                    .foregroundStyle(Home.AgentStatus.blocked.ink)
                Text("The SSH key for \(mismatch.target.hostKeyID) changed since you last trusted it. Only continue if you intentionally reinstalled or rekeyed this server.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: Tokens.Space.xs) {
                    Text("Pinned: \(mismatch.previous.fingerprintSha256)")
                    Text("Now:    \(mismatch.presented.fingerprintSha256)")
                }
                .font(.caption2.monospaced())
                .textSelection(.enabled)
                .padding(Tokens.Space.m)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(.tertiarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: Tokens.Radius.xs))
            }
            .padding(.vertical, Tokens.Space.xs)
            Button("Replace Host Key & Install", role: .destructive, action: replaceHostKey)
            Button("Cancel", role: .cancel) { installer.dismissTrustPrompt() }
        }
    }

    private func progressSection(_ snap: SshInstallSnapshot) -> some View {
        Section("Installing") {
            VStack(alignment: .leading, spacing: Tokens.Space.l) {
                HStack(alignment: .firstTextBaseline, spacing: Tokens.Space.l) {
                    Text(snap.message).font(.headline)
                    Spacer(minLength: 0)
                    Text("\(installer.elapsedSeconds)s")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
                ProgressView(value: snap.progress)
                if let pre = snap.preflight {
                    Text("\(pre.osPretty) · \(pre.arch) · \(pre.hostname)")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                VStack(alignment: .leading, spacing: Tokens.Space.m) {
                    ForEach(snap.steps) { item in
                        HStack(spacing: Tokens.Space.m) {
                            stepIcon(item.state).frame(width: mark, height: mark)
                            Text(item.label)
                                .font(.subheadline.weight(item.state == .running ? .semibold : .regular))
                                .foregroundStyle(stepColor(item.state))
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
            }
            .padding(.vertical, Tokens.Space.xs)
            if !snap.logTail.isEmpty {
                Button("View Install Log (\(snap.logTail.count) lines)", action: openLog)
            }
            Button("Cancel Install", role: .destructive) { installer.cancelInstall() }
        }
    }

    private func banner(id: String, @ViewBuilder _ content: () -> some View) -> some View {
        Section {
            content()
                .accessibilityIdentifier(id)
                .listRowInsets(EdgeInsets())
                .listRowBackground(Color.clear)
        }
    }

    private func stepColor(_ state: SshStepState) -> Color {
        switch state {
        case .running: .primary
        case .failed: Home.AgentStatus.blocked.ink
        case .done, .skipped, .pending: .secondary
        }
    }

    @ViewBuilder
    private func stepIcon(_ state: SshStepState) -> some View {
        switch state {
        case .done, .skipped:
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(Home.AgentStatus.idle.color)
                .accessibilityLabel("Done")
        case .running:
            WorkingOrbit()
        case .failed:
            Image(systemName: "xmark.circle.fill")
                .foregroundStyle(Home.AgentStatus.blocked.color)
                .accessibilityLabel("Failed")
        case .pending:
            Image(systemName: "circle")
                .foregroundStyle(.tertiary)
                .accessibilityLabel("Waiting")
        }
    }
}
