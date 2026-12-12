import SheprdRemoteCore
import SwiftUI

/// A computer's busy CPU and memory peaks over 24 hours to 90 days, to tell
/// when it runs short: one bar per step, the busiest half hour in it.
/// Ranges already read show at once when picked again.
struct ComputerLoadHistorySection: View {
    @Environment(AppModel.self) private var model
    let device: String
    @State private var range: LoadHistory.Range = .day
    @State private var read: [LoadHistory.Range: LoadHistory] = [:]
    /// The computer has no history API.
    @State private var tooOld = false
    /// Why a range could not be read, while nothing of it was.
    @State private var problems: [LoadHistory.Range: String] = [:]

    private var machine: Fleet.Machine? { model.fleet.machines.first { $0.id == device } }
    private var online: Bool {
        if DemoFleet.owns(device) { return true }
        if case .online = machine?.status { return true }
        return false
    }

    var body: some View {
        if !tooOld, online || !read.isEmpty {
            Section {
                Picker("Range", selection: $range) {
                    ForEach(LoadHistory.Range.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .listRowSeparator(.hidden)
                if let history = read[range] {
                    LoadBars(label: "CPU", values: history.cpu, history: history)
                    LoadBars(label: "Memory", values: history.memory, history: history)
                } else if let problem = problems[range] {
                    Text(problem).font(.footnote).foregroundStyle(.secondary)
                } else if !online {
                    // Nothing asks while the computer is out of reach, so
                    // a spinner would never end.
                    Text("This range shows once the computer is back online.")
                        .font(.footnote).foregroundStyle(.secondary)
                } else {
                    HStack {
                        Spacer()
                        ProgressView()
                        Spacer()
                    }
                    .frame(height: 120)
                }
            } header: {
                Text("Usage")
            } footer: {
                if let history = read[range] {
                    Text("\(history.stepText), each its busiest half hour.")
                }
            }
            .task(id: "\(range.rawValue) \(online)") { await follow() }
        }
    }

    /// Reads the range now, then again every few minutes while it shows.
    private func follow() async {
        guard online else { return }
        while !Task.isCancelled {
            await refresh()
            try? await Task.sleep(for: .seconds(300))
        }
    }

    private func refresh() async {
        let range = range
        if DemoFleet.owns(device) {
            read[range] = DemoData.loadHistory(of: device, range: range)
            return
        }
        do {
            read[range] = try await model.fleet.call(device) { client, token in
                try await client.loadHistory(range, bearer: token)
            }
            problems[range] = nil
        } catch RemoteError.status(404, _) {
            tooOld = true
        } catch {
            // What was read stands; with nothing read, say why.
            if read[range] == nil { problems[range] = error.localizedDescription }
        }
    }
}

enum LoadLayout: String, CaseIterable {
    case bars = "Bars"
    case lines = "Lines"
    case heatmap = "Heatmap"
}

/// One measure, oldest first, with its busiest share.
struct LoadBars: View {
    let label: String
    let values: [Int?]
    let history: LoadHistory
    var layout: LoadLayout = .bars

    var body: some View {
        let peak = LoadHistory.peak(values)
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Text(label).font(.subheadline.weight(.semibold))
                Spacer()
                if let peak {
                    Text("Peak \(peak)%")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(Self.color(peak))
                }
            }
            LoadBarStrip(values: values, compact: false, layout: layout)
                .frame(height: 56)
            HStack {
                Text(Self.since(history.start, stepMinutes: history.stepMinutes))
                Spacer()
                let end = Date(timeIntervalSince1970: TimeInterval(history.endMs) / 1000)
                Text(end >= .now ? "Now" : Self.since(end, stepMinutes: history.stepMinutes))
            }
            .font(.caption2)
            .foregroundStyle(.secondary)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(peak.map { "\(label), busiest \($0) percent" } ?? "\(label), no samples")
    }

    /// Match the Machines heatmap thresholds in every layout.
    static func color(_ percent: Int) -> Color {
        if percent >= 85 { return Tokens.Status.blocked }
        if percent >= 65 { return Tokens.Status.working }
        return Tokens.Status.done
    }

    private static func since(_ start: Date, stepMinutes: Int) -> String {
        stepMinutes < 1440
            ? start.formatted(.dateTime.weekday(.abbreviated).hour().minute())
            : start.formatted(.dateTime.month(.abbreviated).day())
    }
}

/// Compact historical CPU and memory bar strips for one computer's row in
/// Settings > Computers, adapting to accessibility Dynamic Type sizes.
struct CompactLoadHistory: View {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let history: LoadHistory

    var body: some View {
        if dynamicTypeSize.isAccessibilitySize {
            VStack(alignment: .leading, spacing: 6) {
                CompactLoadBars(label: "CPU", values: history.cpu)
                CompactLoadBars(label: "MEM", values: history.memory)
            }
        } else {
            HStack(spacing: 12) {
                CompactLoadBars(label: "CPU", values: history.cpu)
                CompactLoadBars(label: "MEM", values: history.memory)
            }
        }
    }
}

private struct CompactLoadBars: View {
    let label: String
    let values: [Int?]

    var body: some View {
        let peak = LoadHistory.peak(values)
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text(label)
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 2)
                if let peak {
                    Text("Peak \(peak)%")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(LoadBars.color(peak))
                }
            }
            LoadBarStrip(values: values, compact: true)
                .frame(height: 22)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(peak.map { "\(label) history, busiest \($0) percent" } ?? "\(label) history, no samples")
    }
}

/// Oldest first, with gaps for intervals where the computer had no samples.
struct LoadBarStrip: View {
    let values: [Int?]
    var compact: Bool
    var layout: LoadLayout = .bars

    var body: some View {
        Canvas { context, size in
            guard !values.isEmpty else { return }
            let rows = layout == .heatmap ? (values.count + 15) / 16 : 1
            let columns = (values.count + rows - 1) / rows
            let width = size.width / CGFloat(columns)
            let height = size.height / CGFloat(rows)
            let gap = min(compact ? 1 : 2, width / 3)
            var previous: CGPoint?
            for (index, reading) in values.enumerated() {
                let x = CGFloat(index % columns) * width
                let y = CGFloat(index / columns) * height
                let fraction = CGFloat(min(max(reading ?? 0, 0), 100)) / 100
                let color = reading.map { LoadBars.color($0) } ?? Color(uiColor: .tertiarySystemFill)
                switch layout {
                case .heatmap:
                    let rect = CGRect(x: x, y: y, width: width - gap, height: height - gap)
                    let tint = reading == nil ? color : color.opacity(0.38 + 0.62 * Double(fraction))
                    context.fill(Path(roundedRect: rect, cornerRadius: gap), with: .color(tint))
                case .bars:
                    guard reading != nil else { continue }
                    let bar = max(height * fraction, 2)
                    let rect = CGRect(x: x, y: height - bar, width: width - gap, height: bar)
                    context.fill(Path(roundedRect: rect, cornerRadius: gap), with: .color(color))
                case .lines:
                    guard reading != nil else {
                        previous = nil
                        continue
                    }
                    let point = CGPoint(x: x + width / 2, y: gap + (height - 2 * gap) * (1 - fraction))
                    if let previous {
                        var path = Path()
                        path.move(to: previous)
                        path.addLine(to: point)
                        context.stroke(path, with: .color(color), lineWidth: gap)
                    }
                    let dot = CGRect(x: point.x - gap, y: point.y - gap, width: 2 * gap, height: 2 * gap)
                    context.fill(Path(ellipseIn: dot), with: .color(color))
                    previous = point
                }
            }
        }
    }
}
