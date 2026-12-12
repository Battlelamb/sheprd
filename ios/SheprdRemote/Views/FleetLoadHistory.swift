import Observation
import SheprdRemoteCore
import SwiftUI

/// Fetches and caches `LoadHistory` concurrently across online computers for
/// Settings > Computers, driving the compact Total Usage row, the pushed
/// `FleetUsageScreen`, and each computer's row chart from one shared range.
@MainActor
@Observable
final class FleetLoadHistory {
    var range: LoadHistory.Range

    init(range: LoadHistory.Range = .day) {
        self.range = range
    }

    private(set) var byRange: [LoadHistory.Range: [String: LoadHistory]] = [:]
    private(set) var loading: Set<String> = []
    /// Computers that answered 404 (too old to serve `/api/v2/load/history`).
    private(set) var tooOld: Set<String> = []
    private(set) var problems: [LoadHistory.Range: [String: String]] = [:]

    private struct InFlight {
        let token: UInt64
        let task: Task<Void, Never>
    }

    @ObservationIgnored private var tasks: [String: InFlight] = [:]
    @ObservationIgnored private var nextToken: UInt64 = 0
    @ObservationIgnored private var fetchedAt: [LoadHistory.Range: [String: Date]] = [:]
    @ObservationIgnored private var viewers = 0
    /// Same 5-minute refresh cadence as `ComputerLoadHistorySection`.
    static let refreshInterval: TimeInterval = 300

    /// Devices among `computers` that are currently online (or demo-owned).
    static func onlineDevices(for computers: [Computer], machines: [Fleet.Machine]) -> [String] {
        let machinesById = Dictionary(uniqueKeysWithValues: machines.map { ($0.id, $0) })
        return computers.compactMap { computer in
            if DemoFleet.owns(computer.device) { return computer.device }
            if case .online = machinesById[computer.device]?.status { return computer.device }
            return nil
        }
    }

    /// Tracks active screens displaying this loader so pushing `FleetUsageScreen`
    /// does not cancel in-flight fetches started by `ComputersSettingsView`.
    func beginViewing() {
        viewers += 1
    }

    func endViewing() {
        viewers = max(viewers - 1, 0)
        if viewers == 0 {
            cancelAll()
        }
    }

    /// The loaded history for `device` in the currently selected range.
    func history(for device: String) -> LoadHistory? {
        byRange[range]?[device]
    }

    /// Builds `LoadHistory.Source` entries for the computers with loaded history
    /// in the active range, paired with their core count and total RAM when known.
    func sources(for computers: [Computer], machines: [Fleet.Machine]) -> [LoadHistory.Source] {
        let machinesById = Dictionary(uniqueKeysWithValues: machines.map { ($0.id, $0) })
        return computers.compactMap { computer in
            guard let item = history(for: computer.device) else { return nil }
            let load = machinesById[computer.device]?.home?.load
            return LoadHistory.Source(history: item, cores: load?.cores, memoryBytes: load?.memoryBytes)
        }
    }

    /// Whether any computer in `devices` has history loaded in any range.
    func hasAnyHistory(for devices: Set<String>) -> Bool {
        byRange.values.contains { map in map.keys.contains(where: devices.contains) }
    }

    /// The first error recorded in the active range for `devices`, if any.
    func problem(for devices: [String]) -> String? {
        guard let map = problems[range] else { return nil }
        return devices.compactMap { map[$0] }.first
    }

    /// Removes cached entries and cancels in-flight requests for forgotten computers.
    func prune(keeping devices: Set<String>) {
        for device in Array(tasks.keys) where !devices.contains(device) {
            tasks.removeValue(forKey: device)?.task.cancel()
            loading.remove(device)
        }
        for key in Array(byRange.keys) {
            byRange[key] = byRange[key]?.filter { devices.contains($0.key) }
        }
        for key in Array(problems.keys) {
            problems[key] = problems[key]?.filter { devices.contains($0.key) }
        }
        for key in Array(fetchedAt.keys) {
            fetchedAt[key] = fetchedAt[key]?.filter { devices.contains($0.key) }
        }
        tooOld = tooOld.intersection(devices)
    }

    /// Switches the active range, canceling in-flight requests for the previous
    /// range and fetching missing or stale entries for the new one.
    func selectRange(_ newRange: LoadHistory.Range, onlineDevices: [String], fleet: Fleet) {
        if range != newRange {
            cancelAll()
            range = newRange
        }
        sync(onlineDevices: onlineDevices, fleet: fleet)
    }

    /// Keeps `onlineDevices` fresh on the 5-minute cadence while a visible screen's
    /// `.task` is active.
    func follow(onlineDevices: [String], fleet: Fleet) async {
        sync(onlineDevices: onlineDevices, fleet: fleet)
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(Int(Self.refreshInterval)))
            guard !Task.isCancelled else { break }
            sync(onlineDevices: onlineDevices, fleet: fleet)
        }
    }

    /// Ensures every supported online computer has a fresh or in-flight fetch
    /// for the active range, canceling tasks for computers that went offline.
    func sync(onlineDevices: [String], fleet: Fleet, force: Bool = false) {
        let onlineSet = Set(onlineDevices)
        for device in Array(tasks.keys) where !onlineSet.contains(device) {
            tasks.removeValue(forKey: device)?.task.cancel()
            loading.remove(device)
        }
        let activeRange = range
        let now = Date.now
        for device in onlineDevices {
            guard !tooOld.contains(device) else { continue }
            if DemoFleet.owns(device) {
                if let sample = DemoData.loadHistory(of: device, range: activeRange, now: now) {
                    byRange[activeRange, default: [:]][device] = sample
                    fetchedAt[activeRange, default: [:]][device] = now
                    problems[activeRange]?[device] = nil
                }
                continue
            }
            if !force {
                if tasks[device] != nil { continue }
                if let last = fetchedAt[activeRange]?[device],
                   now.timeIntervalSince(last) < Self.refreshInterval
                {
                    continue
                }
            }
            startFetch(device: device, range: activeRange, fleet: fleet)
        }
    }

    /// Forces a fresh fetch across all online computers and awaits completion,
    /// used by pull-to-refresh.
    func refresh(onlineDevices: [String], fleet: Fleet) async {
        cancelAll()
        sync(onlineDevices: onlineDevices, fleet: fleet, force: true)
        let active = tasks.values.map(\.task)
        for task in active {
            await task.value
        }
    }

    /// Cancels all in-flight network tasks.
    func cancelAll() {
        for inFlight in tasks.values { inFlight.task.cancel() }
        tasks.removeAll()
        loading.removeAll()
    }

    private func startFetch(device: String, range requestedRange: LoadHistory.Range, fleet: Fleet) {
        tasks[device]?.task.cancel()
        nextToken += 1
        let token = nextToken
        loading.insert(device)
        let task = Task { [weak self] in
            defer {
                if let self, self.tasks[device]?.token == token {
                    self.tasks[device] = nil
                    self.loading.remove(device)
                }
            }
            do {
                let result = try await fleet.call(device) { client, bearer in
                    try await client.loadHistory(requestedRange, bearer: bearer)
                }
                guard let self, !Task.isCancelled, self.tasks[device]?.token == token,
                      self.range == requestedRange
                else { return }
                self.byRange[requestedRange, default: [:]][device] = result
                self.fetchedAt[requestedRange, default: [:]][device] = .now
                self.problems[requestedRange]?[device] = nil
            } catch RemoteError.status(404, _) {
                guard let self, !Task.isCancelled, self.tasks[device]?.token == token else { return }
                self.tooOld.insert(device)
                self.problems[requestedRange]?[device] = nil
            } catch is CancellationError {
                return
            } catch {
                guard let self, !Task.isCancelled, self.tasks[device]?.token == token,
                      self.range == requestedRange
                else { return }
                self.problems[requestedRange, default: [:]][device] = error.localizedDescription
            }
        }
        tasks[device] = InFlight(token: token, task: task)
    }
}

/// Compact top row in Settings > Computers summarizing combined fleet CPU and
/// memory history; tapping pushes `FleetUsageScreen` onto the navigation stack.
struct FleetUsageSummarySection: View {
    let loadHistory: FleetLoadHistory
    let computers: [Computer]
    let machines: [Fleet.Machine]
    let onlineDevices: [String]

    private var sources: [LoadHistory.Source] {
        loadHistory.sources(for: computers, machines: machines)
    }

    private var combined: LoadHistory? {
        LoadHistory.combine(sources)
    }

    private var supportedOnlineDevices: [String] {
        onlineDevices.filter { !loadHistory.tooOld.contains($0) }
    }

    private var hasAnyHistory: Bool {
        loadHistory.hasAnyHistory(for: Set(computers.map(\.device)))
    }

    private var shouldShow: Bool {
        combined != nil || !supportedOnlineDevices.isEmpty || hasAnyHistory
    }

    var body: some View {
        if shouldShow {
            Section {
                NavigationLink {
                    FleetUsageScreen(loadHistory: loadHistory)
                        .makesRoomForConnectionToast()
                } label: {
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 7) {
                            Image(systemName: "chart.bar.xaxis")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                                .frame(width: 18)
                            Text("Total Usage")
                                .fontWeight(.medium)
                                .lineLimit(1)
                            Spacer(minLength: 4)
                            if !loadHistory.loading.isEmpty {
                                ProgressView().controlSize(.mini)
                            }
                            Text(loadHistory.range.rawValue)
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                        if let combined {
                            CompactLoadHistory(history: combined)
                                .padding(.top, 1)
                        } else if let problem = loadHistory.problem(for: supportedOnlineDevices),
                                  loadHistory.loading.isEmpty
                        {
                            Text(problem)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        } else if supportedOnlineDevices.isEmpty, loadHistory.loading.isEmpty {
                            Text("This range shows once a computer is back online.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    .padding(.vertical, 2)
                }
            }
        }
    }
}

/// Full-size combined fleet CPU and memory usage screen pushed from the
/// Total Usage row in Settings > Computers, with the shared 24h / 7d / 30d / 90d
/// picker and per-computer breakdown below.
struct FleetUsageScreen: View {
    @Environment(AppModel.self) private var model
    let loadHistory: FleetLoadHistory
    var title = "Total Usage"
    @State private var layout: LoadLayout = .heatmap
    @State private var daily = FleetLoadHistory(range: .month)

    private var listedComputers: [Computer] {
        model.shownComputers
    }

    private var onlineDevices: [String] {
        FleetLoadHistory.onlineDevices(for: listedComputers, machines: model.fleet.machines)
    }

    private var supportedOnlineDevices: [String] {
        onlineDevices.filter { !loadHistory.tooOld.contains($0) }
    }

    private var sources: [LoadHistory.Source] {
        loadHistory.sources(for: listedComputers, machines: model.fleet.machines)
    }

    private var combined: LoadHistory? {
        LoadHistory.combine(sources)
    }

    private var dailyDevices: [String] {
        loadHistory.range == .month ? [] : supportedOnlineDevices
    }

    private func advice(for device: String) -> String {
        let source = loadHistory.range == .month ? loadHistory : daily
        if source.problem(for: [device]) == nil, let history = source.history(for: device) {
            return history.hardwareAdvice
        }
        return source.loading.contains(device) ? "Reading daily peaks…" : "Daily history unavailable for hardware advice."
    }

    @ViewBuilder
    private func readings(_ history: LoadHistory) -> some View {
        LoadBars(label: "CPU", values: history.cpu, history: history, layout: layout)
        LoadBars(label: "Memory", values: history.memory, history: history, layout: layout)
    }

    @ViewBuilder
    private func machine(_ computer: Computer) -> some View {
        let device = computer.device
        let history = loadHistory.history(for: device)
        let online = onlineDevices.contains(device)
        Section {
            NavigationLink {
                ComputerScreen(device: device).makesRoomForConnectionToast()
            } label: {
                Label(model.displayName(computer), systemImage: computer.via == nil ? "laptopcomputer" : "server.rack")
            }
            if !online {
                Text(history == nil ? "Offline" : "Offline · Last recorded history").foregroundStyle(.secondary)
            } else if loadHistory.tooOld.contains(device) {
                Text("Update Sheprd on this computer to read its history.").font(.footnote)
            } else if let problem = loadHistory.problem(for: [device]) {
                Text(problem).font(.footnote).foregroundStyle(.secondary)
            } else if history == nil, loadHistory.loading.contains(device) {
                ProgressView()
            }
            if let history {
                readings(history)
                if online, !loadHistory.tooOld.contains(device) {
                    Text(advice(for: device)).font(.subheadline)
                }
            }
        }
    }

    var body: some View {
        let rangeBinding = Binding<LoadHistory.Range>(
            get: { loadHistory.range },
            set: { newRange in
                loadHistory.selectRange(newRange, onlineDevices: onlineDevices, fleet: model.fleet)
            }
        )
        List {
            Section {
                Picker("Range", selection: rangeBinding) {
                    ForEach(LoadHistory.Range.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .listRowSeparator(.hidden)

                Picker("Chart", selection: $layout) {
                    ForEach(LoadLayout.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .listRowSeparator(.hidden)

                if let combined {
                    readings(combined)
                } else if !loadHistory.loading.isEmpty {
                    HStack {
                        Spacer()
                        ProgressView()
                        Spacer()
                    }
                    .frame(height: 120)
                } else if let problem = loadHistory.problem(for: supportedOnlineDevices) {
                    Text(problem).font(.footnote).foregroundStyle(.secondary)
                } else if supportedOnlineDevices.isEmpty {
                    Text("This range shows once a computer is back online.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            } header: {
                HStack(spacing: 6) {
                    Text("Combined")
                    Spacer()
                    if combined != nil, !loadHistory.loading.isEmpty {
                        ProgressView().controlSize(.mini)
                    }
                }
            } footer: {
                if let combined {
                    Text("Busiest half hour per \(combined.stepUnit) · \(sources.count) of \(listedComputers.count) computers. Oldest first. Amber from 65%, red from 85%. Gaps mean no samples.")
                }
            }
            ForEach(listedComputers, id: \.device) { computer in
                machine(computer)
            }
        }
        .refreshable {
            model.fleet.networkChanged()
            daily.sync(onlineDevices: dailyDevices, fleet: model.fleet, force: true)
            await loadHistory.refresh(onlineDevices: onlineDevices, fleet: model.fleet)
        }
        .task(id: onlineDevices) {
            loadHistory.prune(keeping: Set(listedComputers.map(\.device)))
            await loadHistory.follow(onlineDevices: onlineDevices, fleet: model.fleet)
        }
        .task(id: dailyDevices) {
            daily.prune(keeping: Set(listedComputers.map(\.device)))
            guard !dailyDevices.isEmpty else {
                daily.cancelAll()
                return
            }
            await daily.follow(onlineDevices: dailyDevices, fleet: model.fleet)
        }
        .onChange(of: listedComputers.map(\.device)) { _, devices in
            loadHistory.prune(keeping: Set(devices))
            daily.prune(keeping: Set(devices))
        }
        .onAppear { loadHistory.beginViewing() }
        .onDisappear {
            loadHistory.endViewing()
            daily.cancelAll()
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
    }
}
