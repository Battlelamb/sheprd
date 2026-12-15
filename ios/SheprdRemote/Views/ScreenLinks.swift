import SheprdRemoteCore
import SwiftUI

extension View {
    /// Opens a tapped `ScreenLink` on the computer `device`, the one whose
    /// chat shows it, or the other paired one it names; opens `SharedFileLink`s
    /// and workspace `FileLink`s from that computer; and leaves every other
    /// link to the handler further out, so put it inside `browsesLinks`.
    func opensScreenLinks(on device: String, pane: String? = nil) -> some View {
        modifier(ScreenLinkOpening(device: device, pane: pane))
    }
}

/// Pushes a route onto the stack of a window that shows one chat,
/// terminal, workspace, or changes of its own (iPad).
struct WindowRoutes: Sendable {
    let push: @MainActor @Sendable (Route) -> Void
}

extension EnvironmentValues {
    /// Set by a window of its own; `nil` in the app's main window, whose
    /// root view reads the pending routes.
    @Entry var windowRoutes: WindowRoutes?
}

private struct ScreenLinkOpening: ViewModifier {
    let device: String
    let pane: String?
    @State private var file: SharedFileLink?
    @State private var remoteFile: RemoteFileLinkRequest?
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var outer
    @Environment(\.windowRoutes) private var windowRoutes

    func body(content: Content) -> some View {
        content.environment(\.openURL, OpenURLAction { url in
            if let shared = SharedFileLink(url) {
                file = shared
                return .handled
            }
            if let screen = ScreenLink.screen(url) {
                let computers = model.fleet.machines.map(\.computer)
                guard let target = ScreenLink.device(url, own: device, among: computers) else {
                    model.message = "That is on a computer this phone is not paired with."
                    return .handled
                }
                // The person's own tap: no banner, and no need for "Let agents
                // open screens", which is about agents acting on their own.
                let opened: Bool
                if let windowRoutes {
                    let route = AgentControl.route(for: screen, on: target, fleet: model.fleet)
                    if let route { windowRoutes.push(route) }
                    opened = route != nil
                } else {
                    opened = model.agents.open(screen, on: target, model: model)
                }
                if !opened { model.message = "That is no longer on \(computerName(target))." }
                return .handled
            }
            if let fileLink = FileLink.parse(url) {
                openRemoteFile(fileLink)
                return .handled
            }
            outer(url)
            return .handled
        })
        .sheet(item: $file) { SharedFileViewer(source: .shared($0, device)) }
        .sheet(item: $remoteFile) { RemoteFileLinkSheet(request: $0) }
    }

    private func openRemoteFile(_ link: FileLink) {
        guard let machine = model.fleet.machines.first(where: { $0.id == device }) else {
            model.message = "That computer is not paired with this phone."
            return
        }
        guard let home = machine.home else {
            model.message = "\(machine.computer.name) is not connected yet."
            return
        }
        let current = pane.flatMap { paneId in
            home.workspaces.first { ws in
                ws.chats.contains { $0.pane == paneId }
                    || ws.terminals.contains { $0.agent?.pane == paneId || $0.panes.contains { $0.pane == paneId } }
            }
        }
        guard let resolved = FileLink.resolve(link, currentWorkspace: current, workspaces: home.workspaces) else {
            model.message = "That file is outside \(machine.computer.name)’s open workspaces."
            return
        }
        guard let branch = resolved.workspace.branch, !branch.isEmpty else {
            model.message = "Files can only be opened on a workspace with an active branch."
            return
        }
        remoteFile = RemoteFileLinkRequest(
            key: WorkspaceKey(device: device, workspace: resolved.workspace.id),
            branch: branch,
            cwd: resolved.workspace.cwd,
            relativePath: resolved.relativePath,
            absolutePath: resolved.absolutePath,
            startLine: resolved.startLine,
            endLine: resolved.endLine
        )
    }

    private func computerName(_ device: String) -> String {
        model.fleet.machines.first { $0.id == device }?.computer.name ?? "your computer"
    }
}
