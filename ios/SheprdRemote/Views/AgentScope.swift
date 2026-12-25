import SheprdRemoteCore
import SwiftUI

/// The repository or workspace the agent lists show, kept on this phone and
/// shared by its windows. Read it through `AppModel.agentScope`: the
/// workspace may have closed since.
@MainActor
@Observable
final class AgentScopeStore {
    private static let key = "agentScope"

    private static let onlineKey = "homeOnlineOnly"

    var onlineOnly: Bool {
        didSet { UserDefaults.standard.set(onlineOnly, forKey: Self.onlineKey) }
    }

    /// A tapped label is a temporary filter, separate from saved computer tags.
    var label: String?

    func toggleLabel(_ name: String) {
        label = label?.lowercased() == name.lowercased() ? nil : name
    }

    var scope: AgentScope? {
        didSet { UserDefaults.standard.set(scope.flatMap { try? JSONEncoder().encode($0) }, forKey: Self.key) }
    }

    init() {
        onlineOnly = UserDefaults.standard.bool(forKey: Self.onlineKey)
        scope = UserDefaults.standard.data(forKey: Self.key).flatMap { try? JSONDecoder().decode(AgentScope.self, from: $0) }
    }
}

extension AppModel {
    /// The scope the agent lists show, while a workspace on a computer the
    /// tag filter leaves still falls in it. One the tag or computer chosen
    /// since hides would otherwise empty the list, with no choice left in
    /// the menu to clear it; it applies again once its computer shows.
    var agentScope: AgentScope? {
        AgentScope.active(agentScopeStore.scope, among: shownHomes)
    }

    /// Whether the agent lists show what runs in `workspace` on `computer`:
    /// a computer the tag filter leaves, in the chosen repository or
    /// workspace. Read once per list, not per row.
    func agentListFilter() -> (Computer, Home.Workspace, [String]?) -> Bool {
        // Keep the selected workspace in force while its computer reconnects.
        var shown = tagFilter.shown(among: shownComputers)
        if agentScopeStore.onlineOnly {
            shown.formIntersection(fleet.signals.connections.filter(\.isOnline).map(\.id))
        }
        let scope = agentScope
        let label = agentScopeStore.label
        return { computer, workspace, labels in
            shown.contains(computer.device) && scope?.contains(workspace, on: computer.device) != false
                && workspace.matchesAgentLabel(label, agent: labels)
        }
    }

    /// The homes of the computers the tag filter leaves, which the scopes
    /// offered and applied come from.
    var shownHomes: [(device: String, home: Home)] {
        let shown = tagFilter.shown(among: shownComputers)
        return fleet.machines.compactMap { machine in
            guard shown.contains(machine.id), let home = machine.home else { return nil }
            return (machine.id, home)
        }
    }
}

/// Narrows Home's and the iPad sidebar's agents, from beside their sort
/// menu: to the computers with a tag, to one computer, and to a repository
/// or one of its workspaces. Filled while any of them applies.
///
/// The computers and workspaces change with every agent's status; it is a
/// `StableMenu`, replaced only when what it offers changes, so an open menu
/// stays where it was scrolled.
struct AgentFilterMenu: View {
    var inbox: ((ChatInbox.Folder) -> Void)?
    @Environment(AppModel.self) private var model

    var body: some View {
        let choices = choices
        StableMenu(
            systemImage: choices.filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle",
            accessibilityLabel: choices.filtered ? "Filter agents, filtered" : "Filter agents",
            entries: entries(choices)
        )
    }

    private func entries(_ choices: AgentFilterChoices) -> [MenuEntry] {
        let model = self.model
        let tag = choices.tag
        let scope = choices.scope
        func toggle(_ title: String, on: Bool, set: @escaping (Bool) -> Void) -> MenuEntry {
            .toggle(title, isOn: on) { value in withAnimation(.snappy) { set(value) } }
        }
        func option(_ title: String, scope chosen: AgentScope) -> MenuEntry {
            toggle(title, on: scope == chosen) { model.agentScopeStore.scope = $0 ? chosen : nil }
        }
        var entries: [MenuEntry] = [
            .button("Show All Agents", systemImage: "xmark.circle", isDisabled: !choices.filtered) {
                withAnimation(.snappy) {
                    model.tagFilter.tag = nil
                    model.tagFilter.device = nil
                    model.agentScopeStore.onlineOnly = false
                    model.agentScopeStore.scope = nil
                    model.agentScopeStore.label = nil
                }
            },
            toggle("Online Computers Only", on: choices.onlineOnly) { model.agentScopeStore.onlineOnly = $0 },
        ]
        if let inbox {
            let listed = model.agentListFilter()
            let chats = model.fleet.chatItems.filter { listed($0.computer, $0.workspace, $0.chat.labels) }
            entries.append(.section("Inbox", ChatInbox.Folder.allCases.map { folder in
                let count = chats.count { $0.inboxFolder == folder }
                let name = folder == .active ? folder.rawValue : "\(folder.rawValue) (\(count))"
                return .button(name) { inbox(folder) }
            }))
        }
        if !choices.tags.isEmpty {
            entries.append(.section("Tags", choices.tags.map { name in
                toggle(name, on: name == tag) { model.tagFilter.choose(tag: $0 ? name : nil, among: model.shownComputers) }
            }))
        }
        if choices.hosts.count > 1 {
            let offline = model.fleet.signals.offlineDevices
            entries.append(.section("Computers", choices.hosts.map { host in
                let disconnected = offline.contains(host.device)
                return .toggle(
                    host.name, systemImage: disconnected ? "wifi.slash" : nil,
                    accessibilityLabel: disconnected ? "\(host.name), \(String(localized: "Offline"))" : nil,
                    isOn: host.device == choices.device
                ) { selected in
                    withAnimation(.snappy) { model.tagFilter.device = selected ? host.device : nil }
                }
            }))
        }
        if !choices.repositories.isEmpty {
            entries.append(.section("Repositories", choices.repositories.map { repository in
                let chosen = scope == repository.scope || repository.places.contains { $0.scope == scope }
                return .submenu(repository.name, systemImage: chosen ? "checkmark" : "folder", [
                    option("All of \(repository.name)", scope: repository.scope),
                    .section(nil, repository.places.map { option($0.title, scope: $0.scope) }),
                ])
            }))
        }
        return entries
    }

    private var choices: AgentFilterChoices {
        let computers = model.shownComputers
        let tag = ComputerTags.active(model.tagFilter.tag, among: computers)
        let shownDevices = model.tagFilter.shown(among: computers)
        let workspaces = model.fleet.signals.filterWorkspaces.filter { shownDevices.contains($0.device) }
        let activeScope: AgentScope? = if let chosen = model.agentScopeStore.scope {
            workspaces.contains { ws in
                switch chosen {
                case let .repository(name): ws.repositoryName == name
                case let .workspace(device, id): ws.device == device && ws.id == id
                }
            } ? chosen : nil
        } else {
            nil
        }
        var grouped: [String: [FleetSignals.FilterWorkspace]] = [:]
        for ws in workspaces where ws.runsAgent {
            grouped[ws.repositoryName, default: []].append(ws)
        }
        let repos: [AgentFilterChoices.Repository] = grouped
            .sorted { $0.key.localizedStandardCompare($1.key) == .orderedAscending }
            .map { repoName, places in
                let multiDevice = Set(places.map(\.device)).count > 1
                let items = places.map { ws -> AgentFilterChoices.Place in
                    let base = ws.label == repoName ? (ws.branch ?? ws.label) : ws.label
                    let title: String = if multiDevice, let comp = computers.first(where: { $0.device == ws.device }) {
                        "\(base) · \(model.displayName(comp))"
                    } else {
                        base
                    }
                    return .init(title: title, scope: .workspace(device: ws.device, id: ws.id))
                }
                return .init(name: repoName, scope: .repository(repoName), places: items)
            }
        return AgentFilterChoices(
            onlineOnly: model.agentScopeStore.onlineOnly,
            tags: ComputerTags.all(in: computers),
            tag: tag,
            hosts: computers.filter { $0.matches(tag: tag) }.map { .init(device: $0.device, name: model.displayName($0)) },
            device: ComputerTags.active(device: model.tagFilter.device, tag: tag, among: computers),
            scope: activeScope,
            label: model.agentScopeStore.label,
            repositories: repos
        )
    }
}

/// What the agent filter offers and has chosen, by name.
private struct AgentFilterChoices: Equatable {
    struct Host: Equatable {
        var device: String
        var name: String
    }

    struct Repository: Equatable {
        var name: String
        var scope: AgentScope
        var places: [Place]
    }

    struct Place: Equatable {
        var title: String
        var scope: AgentScope
    }

    var onlineOnly: Bool
    var tags: [String]
    var tag: String?
    var hosts: [Host]
    var device: String?
    var scope: AgentScope?
    var label: String?
    var repositories: [Repository]

    var filtered: Bool { onlineOnly || tag != nil || device != nil || scope != nil || label != nil }
}

/// Give the active label a visible way out even when the last match closes.
struct ActiveAgentLabel: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let label = model.agentScopeStore.label {
            Button {
                model.agentScopeStore.label = nil
            } label: {
                TagPill(tag: label, selected: true, symbol: "xmark")
                    .frame(minHeight: Tokens.Size.tapTargetIOS)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Clear label filter, \(label)")
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, Tokens.Space.xxl)
            .background(.bar)
        }
    }
}
