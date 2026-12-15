import SheprdRemoteCore
import SwiftUI

/// Every chat across computers in the order the person chose, a question
/// answered in place. Agents run in terminal tabs join them, so Home lists
/// every agent the computers run. Home shows it.
///
/// Each section folds to its header as a computer does in the Workspaces
/// tab, a status section's header shows its colored dot, and a long list
/// gets an index on its edge with a letter per section and a dot per agent.
struct ChatList: View, Equatable {
    @Environment(AppModel.self) private var model
    @Environment(WindowState.self) private var window: WindowState?
    @AppStorage(ScreenEngine.agentsKey) private var engine = ScreenEngine.swift
    @AppStorage(RowLines.key) private var detailLines = RowLines.detailDefault
    @AppStorage(RowLines.titleKey) private var titleLines = RowLines.titleDefault
    /// Where the rows come from; the list reads it as the model changes.
    var feed: HomeListFeed
    /// Says what `feed` lists, so SwiftUI updates the list only when that
    /// changes, never for the model's own changes, which the list follows
    /// itself.
    var shows: String
    var selectChat: ((PaneKey) -> Void)?
    /// What a swipe or long press asked to close, waiting for confirmation.
    @State private var closing: CloseTarget?
    @State private var forgetting: Computer?
    @State private var controllerBox = HomeControllerBox()
    @Environment(\.openURL) private var openURL

    nonisolated static func == (lhs: ChatList, rhs: ChatList) -> Bool { lhs.shows == rhs.shows }

    /// What `CollapsedStore.home` keeps for `section`: a workspace and a
    /// status may share an id, so the order names it too.
    static func key(_ section: AgentSort.Section<HomeRow>, sort: AgentSort) -> String {
        "\(sort.rawValue)/\(section.id)"
    }

    /// The id a section's header scrolls by.
    static func headerID(_ key: String) -> String { "section/\(key)" }

    var body: some View {
        HomeTable(
            feed: feed, engine: engine, titleLines: titleLines, detailLines: detailLines,
            model: model, window: window, actions: actions, box: controllerBox
        )
        .ignoresSafeArea()
        .onAppear { controllerBox.controller?.setVisible(true) }
        .onDisappear { controllerBox.controller?.setVisible(false) }
        .closeConfirmation($closing)
        .forgetConfirmation($forgetting)
    }

    private var actions: HomeListController.Actions {
        let model = model
        let collapsed = model.collapsed
        return HomeListController.Actions(
            open: { model.pendingRoute = $0 },
            selectChat: selectChat,
            toggle: { key in withAnimation(.snappy) { collapsed.home.toggle(key) } },
            close: { closing = $0 },
            forget: { forgetting = $0 },
            refresh: { model.fleet.networkChanged() },
            openURL: { [openURL] in openURL($0) }
        )
    }
}

/// Non-observable weak box so SwiftUI's `onAppear`/`onDisappear` can pause
/// `HomeListController` when a destination is pushed onto `NavigationStack`.
@MainActor
private final class HomeControllerBox {
    weak var controller: HomeListController?
}

/// Home's UIKit list (`HomeListController`) in SwiftUI.
private struct HomeTable: UIViewControllerRepresentable {
    let feed: HomeListFeed
    let engine: ScreenEngine
    let titleLines: Int
    let detailLines: Int
    let model: AppModel
    let window: WindowState?
    let actions: HomeListController.Actions
    let box: HomeControllerBox

    func makeUIViewController(context: Context) -> HomeListController {
        let controller = HomeListController(model: model, window: window)
        box.controller = controller
        controller.loadViewIfNeeded()
        return controller
    }

    func updateUIViewController(_ controller: HomeListController, context: Context) {
        box.controller = controller
        controller.actions = actions
        controller.show(feed, titleLines: titleLines, detailLines: detailLines, engine: engine)
    }
}
