import SwiftUI
import UIKit

/// Pairing: pick a computer nearby or scan the QR Sheprd shows, compare the
/// matching code with the computer's dialog, and wait for Allow.
struct PairView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var pairing = PairingModel()
    @State private var deviceName = UIDevice.current.name
    @State private var deployingServer = false
    @State private var installingSsh = false

    var body: some View {
        NavigationStack {
            Group {
                switch pairing.step {
                case .idle:
                    scan
                case let .working(text):
                    ProgressView(text)
                case let .code(code):
                    codeView(code)
                case let .paired(name):
                    // The sheet closes on its own unless the computer pairs
                    // the phone with its hosts too; the new computer is
                    // already on the home screen behind it.
                    if let computer = pairing.paired {
                        VStack(alignment: .leading, spacing: 20) {
                            Label("Paired with \(name)", systemImage: "checkmark.circle.fill")
                                .font(.title3.bold()).foregroundStyle(.green)
                            if pairing.voiceExchangeFailed { Text("Paired. The voice account could not be shared. Connect it in Settings → Voice.") }
                            AlsoPairing(computer: computer) { dismiss() }
                            Spacer()
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding()
                    }
                case let .failed(message):
                    ContentUnavailableView {
                        Label("Pairing failed", systemImage: "xmark.octagon")
                    } description: {
                        Text(message)
                    } actions: {
                        Button("Try again") { pairing.cancel() }
                    }
                }
            }
            .haptic(trigger: pairing.step) { _, step in
                if case .paired = step { .success } else { nil }
            }
            .navigationTitle("Pair a computer")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(pairing.paired == nil ? "Cancel" : "Done") {
                        pairing.cancel()
                        dismiss()
                    }
                }
            }
        }
        .onDisappear { pairing.cancel() }
        #if DEBUG
        .task { if UserDefaults.standard.bool(forKey: "openServerDeploy") { deployingServer = true } }
        #endif
        .sheet(isPresented: $deployingServer, onDismiss: {
            if model.serverDeploy.isDeploying || model.serverDeploy.completedServerName != nil {
                dismiss()
            }
        }) {
            ServerDeployView()
        }
        .sheet(isPresented: $installingSsh, onDismiss: {
            if model.sshInstall.isInstalling || model.sshInstall.completedComputerName != nil {
                dismiss()
            }
        }) {
            SshInstallView()
        }
    }

    private var scan: some View {
        Form {
            Section {
                Button {
                    deployingServer = true
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "bolt.horizontal.circle.fill")
                            .font(.title2)
                            .foregroundStyle(Color.accentColor)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Deploy a Sheprd Server")
                                .font(.headline)
                            Text("Launch a beefy DigitalOcean droplet + private relay in ~2 min, auto-paired to this phone.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Image(systemName: "chevron.right")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(.tertiary)
                    }
                    .padding(.vertical, 2)
                }
                .foregroundStyle(.primary)
                Button {
                    installingSsh = true
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "terminal.fill")
                            .font(.title2)
                            .foregroundStyle(Color.accentColor)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Install on an SSH Host")
                                .font(.headline)
                            Text("Install Sheprd on any Linux or macOS machine over SSH and auto-pair this phone.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Image(systemName: "chevron.right")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(.tertiary)
                    }
                    .padding(.vertical, 2)
                }
                .foregroundStyle(.primary)
            } header: {
                Text("Install on a Server")
            }
            // Computers already paired stay listed: the computer may have
            // removed this phone, and pairing again replaces the record.
            let nearby = (model.nearby.computers + model.bluetooth.computers).filter(\.pairing)
            Section {
                ForEach(nearby) { computer in
                    Button {
                        pairing.pair(nearby: computer, bluetooth: model.bluetooth, deviceName: deviceName) { model.add($0) }
                    } label: {
                        HStack {
                            Label(computer.name, systemImage: "laptopcomputer")
                            Spacer()
                            if let machine = model.fleet.machines.first(where: { computer.matches($0.computer.fingerprint) }) {
                                if case .revoked = machine.status {
                                    Text("Revoked").font(.footnote).foregroundStyle(.red)
                                } else {
                                    Text("Paired").font(.footnote).foregroundStyle(.secondary)
                                }
                            }
                            if case .bluetooth = computer.route {
                                Image(systemName: "dot.radiowaves.left.and.right").accessibilityLabel("Bluetooth")
                            } else {
                                Image(systemName: "wifi").accessibilityLabel("Same network")
                            }
                        }
                    }
                }
                if nearby.isEmpty {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Looking for computers nearby").foregroundStyle(.secondary)
                    }
                }
            } header: {
                Text("Nearby")
            } footer: {
                Text("A computer appears here while Remote control > Pair device is open on it.")
            }
            Section {
                QRScanner { text in start(text) }
                    .frame(height: 280)
                    .listRowInsets(EdgeInsets())
            } footer: {
                Text("In Sheprd, open Remote control > Pair device and point the camera at the QR.")
            }
            Section("This phone's name on the computer") {
                TextField("iPhone", text: $deviceName)
            }
        }
    }

    private func codeView(_ code: String) -> some View {
        VStack(spacing: 20) {
            Text("Check that the computer shows the same code, then choose Allow there. Pairing also shares your speaking voice and key with a device that has none.")
                .multilineTextAlignment(.center)
                .foregroundStyle(.secondary)
            Text(spaced(code))
                .font(.system(size: 44, weight: .semibold, design: .monospaced))
                .accessibilityLabel(code.map(String.init).joined(separator: " "))
            ProgressView("Waiting for the computer…")
        }
        .padding()
    }

    /// `428913` as `428 913`, as both screens show it.
    private func spaced(_ code: String) -> String {
        guard code.count == 6 else { return code }
        return "\(code.prefix(3)) \(code.suffix(3))"
    }

    private func start(_ text: String) {
        let name = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        pairing.pair(text, deviceName: name.isEmpty ? "iPhone" : String(name.prefix(64))) { computer in
            model.add(computer)
        }
    }
}
