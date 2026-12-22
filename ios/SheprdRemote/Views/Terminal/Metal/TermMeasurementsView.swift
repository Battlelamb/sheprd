import Metal
import SheprdTerminal
import SwiftUI
import UIKit

/// Settings › Labs › Measurements: records the numbers the terminal spike
/// decides on (docs/ios-terminal-ghostty-spike.md, Measurements) and shows
/// them as one text to copy.
struct TermMeasurementsView: View {
    @State private var recording = TermRecorder.shared.isRecording
    @State private var testing = false
    @State private var copied = false

    var body: some View {
        List {
            Section {
                Toggle("Record Terminals", isOn: $recording)
                Button {
                    testing = true
                    Task {
                        await TermMemoryTest.run()
                        testing = false
                    }
                } label: {
                    LabeledContent("Test Memory") { if testing { ProgressView() } }
                }
                .disabled(!recording || testing)
            } footer: {
                Text("While on, every terminal you open is timed until you turn this off or quit Sheprd. Only counts and times are kept, never what a terminal shows or what you type. Test Memory fills 1, then 5 terminals with 10,000 lines each.")
            }
            if recording || TermRecorder.shared.summary != nil {
                Section("Summary") {
                    // Read again every second while it grows.
                    TimelineView(.periodic(from: .now, by: 1)) { _ in
                        Text(verbatim: TermRecorder.shared.summary ?? "")
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                    }
                    Button(copied ? "Copied" : "Copy Summary", systemImage: copied ? "checkmark" : "doc.on.doc") {
                        UIPasteboard.general.string = TermRecorder.shared.summary
                        copied = true
                    }
                }
            }
        }
        .navigationTitle("Measurements")
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: recording) { _, on in TermRecorder.shared.record(on) }
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(2))
            copied = false
        }
    }
}

/// What a pane costs with its scrollback full: an emulator holding 10,000
/// lines and the renderer that drew them, without the window's own buffers.
@MainActor
enum TermMemoryTest {
    static let lines = 10_000

    static func run() async {
        for count in [1, 5] {
            let before = TermRecorder.footprint
            var panes: [(TermEmulator, TermRenderer)] = []
            for _ in 0..<count {
                guard let pane = await pane() else { return }
                panes.append(pane)
            }
            let each = max(0, TermRecorder.footprint - before) / count
            withExtendedLifetime(panes) { TermRecorder.shared.panes(count, each: each) }
        }
    }

    private static func pane() async -> (TermEmulator, TermRenderer)? {
        let flood = TermRecording.flood(lines: lines, columns: 60)
        guard let emulator = try? TermEmulator(columns: 60, rows: 40),
              let renderer = TermRenderer(metrics: TermCellMetrics(fontSize: 12, scale: 3))
        else { return nil }
        await emulator.consume(flood.events(speed: 0))
        if let frame = emulator.frame(force: true) {
            var scene = TermScene()
            scene.rows = (0..<frame.rows).map { frame.changed[$0] ?? TermGridRow(cells: []) }
            renderer.build(scene)
        }
        return (emulator, renderer)
    }
}
