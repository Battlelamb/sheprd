import OSLog
import SheprdTerminal
import SwiftUI
import UIKit

/// Settings › Labs: features still being tried out, off until switched on.
struct LabsSettingsSection: View {
    @AppStorage(TermRendererLab.key) private var renderer = false

    var body: some View {
        Section {
            Toggle(isOn: $renderer) {
                Label { Text("New terminal renderer") } icon: { SettingsIcon(symbol: "flask.fill", color: .purple) }
            }
            if renderer {
                NavigationLink {
                    TermRendererDemo().makesRoomForConnectionToast()
                } label: {
                    Label { Text("Renderer Demo") } icon: { SettingsIcon(symbol: "play.rectangle.fill", color: .purple) }
                }
            }
            // Also with the renderer off while recording, which times the
            // current view to compare with.
            if renderer || TermRecorder.shared.isRecording {
                NavigationLink {
                    TermMeasurementsView().makesRoomForConnectionToast()
                } label: {
                    Label { Text("Measurements") } icon: { SettingsIcon(symbol: "gauge.with.needle.fill", color: .purple) }
                }
            }
        } header: {
            Text("Labs")
        } footer: {
            Text("Draws terminals with Ghostty's emulator and Metal at up to 120 frames a second, fed the terminal's own output, on computers whose Sheprd streams it. Other terminals keep the current view. Renderer Demo plays recorded output and shows frame timing.")
        }
    }
}

/// The Labs switch for the new terminal renderer.
enum TermRendererLab {
    static let key = "labs.newTerminalRenderer"

    static var enabled: Bool { UserDefaults.standard.bool(forKey: key) }
}

/// Plays recorded terminal output through the new renderer and shows its
/// frame timing, for measurements away from a computer.
struct TermRendererDemo: View {
    enum Recording: String, CaseIterable, Identifiable {
        case agent, top, flood
        var id: Self { self }

        var title: String {
            switch self {
            case .agent: "Agent"
            case .top: "Monitor"
            case .flood: "Flood"
            }
        }
    }

    @Environment(AppModel.self) private var model
    @State private var recording = Self.launchRecording ?? .agent
    @State private var run = 0
    /// The simulator loop's `-rendererDemoSpeed 0` plays everything at once.
    @State private var speed = UserDefaults.standard.object(forKey: "rendererDemoSpeed") == nil
        ? 1 : UserDefaults.standard.double(forKey: "rendererDemoSpeed")
    @State private var stats: TermFrameStats.Summary?
    @State private var problem: String?
    #if DEBUG
    @State private var measuring = false
    #endif

    var body: some View {
        VStack(spacing: 0) {
            Picker("Recording", selection: $recording) {
                ForEach(Recording.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal).padding(.vertical, 8)
            GeometryReader { geometry in
                if !TermEmulator.isAvailable {
                    ContentUnavailableView(
                        "Renderer Not Built", systemImage: "hammer",
                        description: Text("Build libghostty-vt with ios/tools/build-ghostty-vt.sh, then build the app again.")
                    )
                } else if let problem {
                    ContentUnavailableView("Can't Play", systemImage: "exclamationmark.triangle", description: Text(problem))
                } else {
                    TermDemoSurface(recording: recording, speed: speed, size: geometry.size, look: model.termLook.look,
                                    stats: $stats, problem: $problem)
                        // Again when the room changes, to fit it.
                        .id("\(recording.rawValue)-\(run)-\(Int(geometry.size.width))x\(Int(geometry.size.height))")
                }
            }
            statsBar
        }
        .background(Color(red: 0.07, green: 0.07, blue: 0.09))
        .environment(\.colorScheme, .dark)
        .navigationTitle("Renderer Demo")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                Menu {
                    Picker("Speed", selection: $speed) {
                        Text("Recorded speed").tag(1.0)
                        Text("10× faster").tag(10.0)
                        Text("All at once").tag(0.0)
                    }
                } label: {
                    Image(systemName: "speedometer")
                }
                .accessibilityLabel("Playback speed")
                Button {
                    problem = nil
                    run += 1
                } label: {
                    Image(systemName: "arrow.counterclockwise")
                }
                .accessibilityLabel("Play again")
            }
        }
        #if DEBUG
        // The simulator loop's `-rendererDemoMeasure N` records from the
        // start and opens the measurements after N seconds.
        .navigationDestination(isPresented: $measuring) { TermMeasurementsView() }
        .task {
            let seconds = UserDefaults.standard.double(forKey: "rendererDemoMeasure")
            guard seconds > 0 else { return }
            TermRecorder.shared.record(true)
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            await TermMemoryTest.run()
            TermRecorder.shared.logSummary()
            measuring = true
        }
        #endif
        .onChange(of: recording) { problem = nil }
        .onChange(of: speed) { run += 1 }
    }

    /// The simulator loop's `-openRendererDemo agent|top|flood`.
    private static var launchRecording: Recording? {
        #if DEBUG
        UserDefaults.standard.string(forKey: "openRendererDemo").flatMap(Recording.init(rawValue:))
        #else
        nil
        #endif
    }

    private var statsBar: some View {
        HStack(spacing: 14) {
            if let stats {
                metric("fps", String(format: "%.0f", stats.fps))
                metric("p50", String(format: "%.2f ms", stats.p50))
                metric("p95", String(format: "%.2f ms", stats.p95))
                metric("max", String(format: "%.1f ms", stats.worst))
                metric("late", "\(stats.late)")
            } else {
                Text("Idle: no frames drawn").font(.caption).foregroundStyle(.secondary)
            }
        }
        .font(.caption.monospacedDigit())
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
        .background(.bar)
    }

    private func metric(_ label: String, _ value: String) -> some View {
        VStack(spacing: 1) {
            Text(value).fontWeight(.semibold)
            Text(label).foregroundStyle(.secondary)
        }
    }
}

/// The renderer fed one recording, from a background task.
private struct TermDemoSurface: UIViewRepresentable {
    let recording: TermRendererDemo.Recording
    let speed: Double
    let size: CGSize
    let look: TermLook
    @Binding var stats: TermFrameStats.Summary?
    @Binding var problem: String?

    final class Coordinator {
        var feeding: Task<Void, Never>?
        /// Whether the recorder counts it as open.
        var counted = false
        deinit { feeding?.cancel() }
    }

    private static let log = Logger(subsystem: "so.pen.herdr.remote", category: "term-renderer")

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UIView {
        let loaded: TermRecording
        do {
            loaded = try Self.load(recording, fitting: size, scale: context.environment.displayScale)
        } catch {
            let reason = error.localizedDescription
            Task { @MainActor in problem = reason }
            return UIView()
        }
        let emulator: TermEmulator
        do {
            emulator = try TermEmulator(columns: loaded.columns, rows: loaded.rows)
        } catch {
            let reason = "The emulator could not start (\(error))."
            Task { @MainActor in problem = reason }
            return UIView()
        }
        let scale = context.environment.displayScale
        let host = TermScrollHost(emulator: emulator,
                                  fontSize: TermCellMetrics.fontSize(fitting: loaded.columns, in: size.width - 4,
                                                                    rows: loaded.rows, height: size.height - 2, font: look.font),
                                  scale: scale, look: look)
        let name = recording.rawValue
        // Frames count for the demo, apart from terminals'.
        host.terminal.measured = (.demo, nil)
        TermRecorder.shared.opened(.demo)
        context.coordinator.counted = true
        host.terminal.onStats = { summary in
            stats = summary
            // For the spike's measurements: `log stream --predicate 'category == "term-renderer"'`.
            Self.log.info("""
            \(name, privacy: .public) frames=\(summary.frames) fps=\(summary.fps, format: .fixed(precision: 1)) \
            p50=\(summary.p50, format: .fixed(precision: 2))ms p95=\(summary.p95, format: .fixed(precision: 2))ms \
            max=\(summary.worst, format: .fixed(precision: 2))ms late=\(summary.late) refresh=\(summary.refresh, format: .fixed(precision: 2))ms
            """)
        }
        // Paste types into the recording's screen, as a shell would echo it.
        host.onPaste = { text in emulator.write(Data(text.utf8)) }
        #if DEBUG
        host.debugLaunch()
        #endif
        let events = loaded.events(speed: speed)
        context.coordinator.feeding = Task.detached(priority: .userInitiated) {
            await emulator.consume(events)
        }
        return host
    }

    func updateUIView(_ view: UIView, context: Context) {}

    static func dismantleUIView(_ view: UIView, coordinator: Coordinator) {
        coordinator.feeding?.cancel()
        if coordinator.counted { TermRecorder.shared.closed(.demo) }
    }

    private static func load(_ recording: TermRendererDemo.Recording, fitting size: CGSize,
                             scale: CGFloat) throws -> TermRecording {
        switch recording {
        case .flood:
            // As many rows as the room holds, as a pane sized to the phone.
            let columns = 60
            let metrics = TermCellMetrics(fontSize: TermCellMetrics.fontSize(fitting: columns, in: size.width - 4), scale: scale)
            var flood = TermRecording.flood(lines: 10_000, columns: columns)
            flood.rows = max(5, Int(size.height / metrics.cellSize.height))
            return flood
        case .agent, .top:
            guard let url = Bundle.main.url(forResource: recording.rawValue, withExtension: "cast", subdirectory: "term") else {
                throw CocoaError(.fileNoSuchFile)
            }
            return try TermRecording(cast: Data(contentsOf: url))
        }
    }
}
