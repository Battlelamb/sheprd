import ImageIO
import SheprdRemoteCore
import SwiftUI
import UIKit

private let maxDecodedFrameDimension = 4096
private let maxDecodedFramePixels = 4096 * 2560

/// Verifies JPEG header pixel dimensions via ImageIO without decoding pixels so a
/// crafted decompression-bomb image can never OOM the iOS app.
private func safeDecodeMachineImage(_ data: Data) -> UIImage? {
    guard let source = CGImageSourceCreateWithData(data as CFData, nil),
          let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = props[kCGImagePropertyPixelWidth] as? Int,
          let height = props[kCGImagePropertyPixelHeight] as? Int,
          width > 0, height > 0,
          width <= maxDecodedFrameDimension, height <= maxDecodedFrameDimension,
          width * height <= maxDecodedFramePixels else {
        return nil
    }
    return UIImage(data: data)
}

/// Toolbar button shown in an ACP chat when the chat is using a Sheprd VM.
struct LiveMachineButton: View {
    let machine: Home.Machine
    let active: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Circle()
                    .fill(machine.isRunning ? Color.green : Color.orange)
                    .frame(width: 6, height: 6)
                Image(systemName: machine.isAndroid ? "iphone" : "desktopcomputer")
                    .font(.system(size: 13, weight: .semibold))
            }
            .foregroundStyle(active ? Color.accentColor : Color.primary)
            .modifier(BarButtonFrame())
        }
        .accessibilityLabel(active ? "Hide live session for \(machine.name)" : "Show live session for \(machine.name)")
    }
}

/// Shared adaptive frame streamer for one VM on a paired computer.
/// Never fetches frames while inactive, paused, or backgrounded; uses conditional
/// `304 Not Modified` requests, backs off smoothly when idle, and supports an
/// "On action" mode that captures 1 crisp frame per agent action (0 background polling).
@MainActor
@Observable
final class LiveMachineStream {
    private static let modeKey = "sheprd.vm.streamMode"

    let recording = StreamRecording()
    private var targetKey: String?
    var image: UIImage?
    var lastHash: String?
    var lastBytes: Int = 0
    var problem: String?
    var pacer: MachineFramePacer
    var manualRefreshToken: Int = 0

    init() {
        let saved = UserDefaults.standard.string(forKey: Self.modeKey)
            .flatMap(MachineStreamMode.init(rawValue:))
        let initial: MachineStreamMode = (saved == nil || saved == .paused) ? .live : saved!
        self.pacer = MachineFramePacer(mode: initial)
    }

    private func keyFor(device: String, machineName: String, hostId: String?, displayId: String?) -> String {
        "\(device):\(displayId ?? machineName):\(hostId ?? "")"
    }

    func syncTarget(device: String, machine: Home.Machine?) {
        let nextKey = machine.map { keyFor(device: device, machineName: $0.name, hostId: $0.hostId, displayId: $0.displayId) }
        guard targetKey != nextKey else { return }
        recording.reset()
        targetKey = nextKey
        image = nil
        lastHash = nil
        lastBytes = 0
        problem = nil
        pacer.unchangedStreak = 0
    }

    @ViewBuilder
    func recordingActions(for machine: Home.Machine) -> some View {
        Button {
            self.recording.toggle()
        } label: {
            if recording.active {
                Label("Stop recording", systemImage: "stop.circle.fill").foregroundStyle(.red)
            } else if recording.saving {
                Text("Saving…")
            } else {
                Label(recording.failed ? "Recording failed. Retry" : "Record", systemImage: recording.failed ? "exclamationmark.triangle" : "record.circle")
            }
        }
        .labelStyle(.iconOnly)
        .disabled(!recording.active && (!recording.ready || problem != nil || !machine.isRunning || pacer.mode == .paused))
        .task { await self.recording.refresh() }
        if !recording.saved.isEmpty {
            Menu {
                ForEach(recording.saved, id: \.self) { url in
                    let stamp = url.lastPathComponent.split(separator: "-").dropFirst().first
                    let date = Date(timeIntervalSince1970: TimeInterval(String(stamp ?? "")) ?? 0)
                    ShareLink(item: url) {
                        Text(date.formatted(date: .abbreviated, time: .standard))
                    }
                }
            } label: {
                Label("Share saved recordings", systemImage: "square.and.arrow.up").labelStyle(.iconOnly)
            }
        }
    }

    func cycleSpeed() {
        pacer.toggleSpeed()
        if pacer.mode != .paused {
            UserDefaults.standard.set(pacer.mode.rawValue, forKey: Self.modeKey)
        }
    }

    func requestSnapshot() {
        manualRefreshToken &+= 1
    }

    func statusLabel(machine: Home.Machine) -> String {
        if pacer.mode == .paused { return "Paused" }
        if !machine.isRunning { return machine.state.capitalized }
        switch pacer.mode {
        case .slow:
            return lastBytes > 0 ? "Eco · \((lastBytes + 1023) / 1024) KB" : "Eco"
        case .onAction:
            return lastBytes > 0 ? "On action · \((lastBytes + 1023) / 1024) KB" : "On action"
        case .live:
            if pacer.unchangedStreak >= 2 { return "Live · idle" }
            return lastBytes > 0 ? "Live · \((lastBytes + 1023) / 1024) KB" : "Live"
        case .paused:
            return "Paused"
        }
    }

    func fetchOnce(
        device: String,
        machineName: String,
        hostId: String?,
        displayId: String? = nil,
        expanded: Bool,
        fleet: Fleet
    ) async -> UInt64? {
        let expectedKey = keyFor(device: device, machineName: machineName, hostId: hostId, displayId: displayId)
        if targetKey != expectedKey {
            recording.reset()
            targetKey = expectedKey
            image = nil
            lastHash = nil
            lastBytes = 0
            problem = nil
            pacer.unchangedStreak = 0
        }
        let params = recording.request ?? pacer.requestParams(expanded: expanded)
        let since = lastHash
        let started = ContinuousClock.now
        do {
            let result = try await fleet.call(device) { client, token in
                if let displayId {
                    try await client.displayFrame(
                        id: displayId,
                        width: params.width,
                        quality: params.quality,
                        since: since,
                        bearer: token
                    )
                } else {
                    try await client.machineFrame(
                        name: machineName,
                        hostId: hostId,
                        width: params.width,
                        quality: params.quality,
                        since: since,
                        bearer: token
                    )
                }
            }
            guard targetKey == expectedKey else { return nil }
            // Record can pin the previous picture's profile while this request
            // is in flight. Retry without advancing the hash or resizing the clip.
            if let pinned = recording.request, pinned != params { return 0 }
            let elapsed = ContinuousClock.now - started
            let rttMs = UInt64(max(0, elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000))
            problem = nil
            lastHash = result.hash
            switch result {
            case let .image(data, _, _, _):
                lastBytes = data.count
                if let decoded = safeDecodeMachineImage(data) {
                    image = decoded
                    recording.accept(data, width: Int(decoded.size.width), height: Int(decoded.size.height), params: params)
                } else {
                    recording.stop()
                }
            case .unchanged:
                break
            }
            return pacer.record(changed: result.changed, rttMs: rttMs, expanded: expanded)
        } catch is CancellationError {
            return nil
        } catch {
            guard targetKey == expectedKey else { return nil }
            recording.stop()
            problem = error.localizedDescription
            return max(pacer.record(changed: false, rttMs: 1000, expanded: expanded), 1500)
        }
    }

    func run(
        device: String,
        machineName: String,
        hostId: String?,
        displayId: String? = nil,
        expanded: Bool,
        settleBeforeSingleShot: Bool = false,
        fleet: Fleet
    ) async {
        if pacer.mode == .onAction && settleBeforeSingleShot {
            try? await Task.sleep(for: .milliseconds(220))
        }
        while !Task.isCancelled {
            if pacer.mode == .paused {
                return
            }
            guard let delayMs = await fetchOnce(
                device: device,
                machineName: machineName,
                hostId: hostId,
                displayId: displayId,
                expanded: expanded,
                fleet: fleet
            ) else {
                return
            }
            if delayMs == 0 { continue }
            if !pacer.mode.pollsPeriodically { return }
            try? await Task.sleep(for: .milliseconds(Int(delayMs)))
        }
    }
}

/// Compact inline live VM preview card docked inside a chat screen.
struct LiveMachineBanner: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    let device: String
    let machine: Home.Machine
    @Bindable var stream: LiveMachineStream
    let onExpand: () -> Void
    let onClose: () -> Void

    private var streamKey: String {
        let actionPart = stream.pacer.mode == .onAction ? ":\(machine.actionSeq):\(stream.manualRefreshToken)" : ""
        return "\(device):\(machine.id):\(scenePhase == .active ? 1 : 0):\(stream.pacer.mode.rawValue)\(actionPart)"
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Circle()
                    .fill(dotColor)
                    .frame(width: 7, height: 7)
                Text(verbatim: machine.name)
                    .font(.caption.weight(.semibold))
                    .lineLimit(1)
                if let host = machine.host {
                    Text(verbatim: host)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(.fill.tertiary, in: Capsule())
                        .lineLimit(1)
                }
                Text(stream.statusLabel(machine: machine))
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer(minLength: 4)
                stream.recordingActions(for: machine)
                Button {
                    stream.cycleSpeed()
                } label: {
                    Text(stream.pacer.mode == .paused ? stream.pacer.resumeMode.label : stream.pacer.mode.label)
                        .font(.caption2.weight(.semibold))
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(.fill.secondary, in: Capsule())
                }
                .buttonStyle(.plain)
                if stream.pacer.mode == .onAction {
                    Button {
                        stream.requestSnapshot()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                            .font(.caption)
                            .frame(width: 24, height: 24)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Refresh frame")
                }
                Button {
                    stream.recording.stop()
                    stream.pacer.togglePause()
                } label: {
                    Image(systemName: stream.pacer.mode == .paused ? "play.fill" : "pause.fill")
                        .font(.caption)
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(stream.pacer.mode == .paused ? "Resume live session" : "Pause live session")
                Button(action: onExpand) {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.caption)
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Expand live session")
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.semibold))
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close live session")
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)

            Divider()

            ZStack {
                Color.black
                if let uiImage = stream.image {
                    Image(uiImage: uiImage)
                        .resizable()
                        .scaledToFit()
                        .onTapGesture(perform: onExpand)
                } else {
                    VStack(spacing: 6) {
                        ProgressView().tint(.white)
                        Text(stream.problem ?? "Connecting to \(machine.name)…")
                            .font(.caption)
                            .foregroundStyle(.white.opacity(0.75))
                            .multilineTextAlignment(.center)
                            .padding(.horizontal, 12)
                    }
                }
            }
            .frame(maxWidth: .infinity)
            .frame(height: 185)
            .overlay(alignment: .bottomLeading) {
                if let action = machine.lastAction, !action.isEmpty {
                    HStack(spacing: 5) {
                        Circle().fill(Color.accentColor).frame(width: 6, height: 6)
                        Text(verbatim: action)
                            .font(.caption2)
                            .lineLimit(1)
                    }
                    .foregroundStyle(.white)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(.black.opacity(0.72), in: Capsule())
                    .padding(.leading, 8)
                    .padding(.bottom, 6)
                }
            }
            .overlay(alignment: .top) {
                if let problem = stream.problem, stream.image != nil {
                    Text(problem)
                        .font(.caption2)
                        .foregroundStyle(.white)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(.black.opacity(0.7), in: Capsule())
                        .padding(.top, 6)
                }
            }
        }
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(.separator, lineWidth: 0.5)
        )
        .padding(.horizontal, 12)
        .task(id: streamKey) {
            stream.syncTarget(device: device, machine: machine)
            guard scenePhase == .active, stream.pacer.mode != .paused else { return }
            await stream.run(
                device: device,
                machineName: machine.name,
                hostId: machine.hostId,
                displayId: machine.displayId,
                expanded: false,
                settleBeforeSingleShot: stream.image != nil && machine.actionSeq > 0,
                fleet: model.fleet
            )
        }
    }

    private var dotColor: Color {
        if stream.pacer.mode == .paused { return .secondary }
        if !machine.isRunning { return .orange }
        return stream.pacer.unchangedStreak >= 2 ? .blue : .green
    }
}

/// Full-screen zoomable live VM viewer sheet.
struct LiveMachineSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    let device: String
    let machine: Home.Machine
    @Bindable var stream: LiveMachineStream
    @State private var scale: CGFloat = 1.0
    @State private var lastScale: CGFloat = 1.0

    private var streamKey: String {
        let actionPart = stream.pacer.mode == .onAction ? ":\(machine.actionSeq):\(stream.manualRefreshToken)" : ""
        return "full:\(device):\(machine.id):\(scenePhase == .active ? 1 : 0):\(stream.pacer.mode.rawValue)\(actionPart)"
    }

    var body: some View {
        NavigationStack {
            ZStack {
                Color.black.ignoresSafeArea()
                if let uiImage = stream.image {
                    Image(uiImage: uiImage)
                        .resizable()
                        .scaledToFit()
                        .scaleEffect(scale)
                        .gesture(
                            MagnifyGesture()
                                .onChanged { value in
                                    scale = max(1.0, min(4.0, lastScale * value.magnification))
                                }
                                .onEnded { _ in
                                    lastScale = scale
                                }
                        )
                        .onTapGesture(count: 2) {
                            withAnimation(.snappy) {
                                scale = scale > 1.0 ? 1.0 : 2.0
                                lastScale = scale
                            }
                        }
                } else {
                    VStack(spacing: 10) {
                        ProgressView().tint(.white)
                        Text(stream.problem ?? "Connecting to \(machine.name)…")
                            .font(.subheadline)
                            .foregroundStyle(.white.opacity(0.8))
                            .multilineTextAlignment(.center)
                            .padding(.horizontal, 24)
                    }
                }
            }
            .overlay(alignment: .bottomLeading) {
                if let action = machine.lastAction, !action.isEmpty {
                    HStack(spacing: 6) {
                        Circle().fill(Color.accentColor).frame(width: 7, height: 7)
                        Text(verbatim: action)
                            .font(.caption)
                            .lineLimit(1)
                    }
                    .foregroundStyle(.white)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(.black.opacity(0.75), in: Capsule())
                    .padding(.leading, 14)
                    .padding(.bottom, 16)
                }
            }
            .navigationTitle(machine.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Text(stream.statusLabel(machine: machine))
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    stream.recordingActions(for: machine)
                    Button {
                        stream.cycleSpeed()
                    } label: {
                        Text(stream.pacer.mode == .paused ? stream.pacer.resumeMode.label : stream.pacer.mode.label)
                            .font(.caption.weight(.semibold))
                    }
                    if stream.pacer.mode == .onAction {
                        Button {
                            stream.requestSnapshot()
                        } label: {
                            Image(systemName: "arrow.clockwise")
                        }
                    }
                    Button {
                        stream.recording.stop()
                        stream.pacer.togglePause()
                    } label: {
                        Image(systemName: stream.pacer.mode == .paused ? "play.fill" : "pause.fill")
                    }
                    Button { dismiss() } label: {
                        Image(systemName: "xmark")
                    }
                }
            }
        }
        .task(id: streamKey) {
            stream.syncTarget(device: device, machine: machine)
            guard scenePhase == .active, stream.pacer.mode != .paused else { return }
            await stream.run(
                device: device,
                machineName: machine.name,
                hostId: machine.hostId,
                displayId: machine.displayId,
                expanded: true,
                settleBeforeSingleShot: stream.image != nil && machine.actionSeq > 0,
                fleet: model.fleet
            )
        }
    }
}
