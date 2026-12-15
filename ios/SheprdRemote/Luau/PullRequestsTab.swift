import SwiftUI

/// The Pull Requests tab as Settings › Developer picks it: the SwiftUI
/// list, or the same screen in Luau drawn by MoonKit. Switching is live,
/// with no relaunch.
struct PullRequestsTab: View {
    @AppStorage(ScreenEngine.pullRequestsKey) private var engine = ScreenEngine.swift

    var body: some View {
        GitHubTab(engine: engine)
    }
}

/// The original Swift screen (default) or its Luau version.
enum ScreenEngine: String, CaseIterable, Identifiable {
    case swift, luau

    var id: Self { self }

    static let pullRequestsKey = "pullRequestsEngine"
    static let agentsKey = "agentsEngine"

    var title: String {
        switch self {
        case .swift: "SwiftUI"
        case .luau: "Luau"
        }
    }
}

/// Settings › Developer: which engine draws the screens moved to Luau.
struct DeveloperSettingsSection: View {
    @AppStorage(ScreenEngine.pullRequestsKey) private var pullRequests = ScreenEngine.swift
    @AppStorage(ScreenEngine.agentsKey) private var agents = ScreenEngine.swift

    var body: some View {
        Section {
            Picker(selection: $agents) {
                Text("UIKit").tag(ScreenEngine.swift)
                Text("Luau").tag(ScreenEngine.luau)
            } label: {
                Label { Text("Agents List") } icon: { SettingsIcon(symbol: "hammer.fill", color: .gray) }
            }
            .pickerStyle(.menu)
            Picker(selection: $pullRequests) {
                ForEach(ScreenEngine.allCases) { Text($0.title).tag($0) }
            } label: {
                Label { Text("PRs Tab") } icon: { SettingsIcon(symbol: "hammer.fill", color: .gray) }
            }
            .pickerStyle(.menu)
            #if DEBUG
            NavigationLink {
                CatalogIndex()
            } label: {
                Label { Text("Design Catalog") } icon: { SettingsIcon(symbol: "paintpalette.fill", color: .pink) }
            }
            #endif
        } header: {
            Text("Developer")
        } footer: {
            Text("Switch each list to Luau to compare performance. Changes take effect immediately.")
        }
    }
}
