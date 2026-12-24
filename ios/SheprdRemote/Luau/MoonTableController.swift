import MoonKit
import MoonUI
import Observation
import SheprdRemoteCore
import SwiftUI
import UIKit

/// Implemented by Luau providers (`PullRequestsProvider`, `IssuesProvider`) so
/// `MoonTableController` can pause observation while off-screen and defer
/// republications while scrolling.
@MainActor
protocol MoonListProvider: AnyObject {
    var isScrolling: () -> Bool { get set }
    func pause()
    func resume()
    func settleIfNeeded()
}

/// Low-frequency chrome state published from a MoonFrame `ui.list` root node
/// so SwiftUI toolbars, search, and empty overlays update ONLY when they
/// actually change — never while scrolling or on row data churn.
@MainActor
@Observable
final class MoonListChrome {
    struct SearchConfig: Equatable {
        let change: String
        let prompt: String
        let value: String
    }

    struct ToolbarPickerOption: Equatable, Identifiable {
        let value: String
        let label: String
        let icon: String?
        var id: String { value }
    }

    struct ToolbarMenu: Equatable, Identifiable {
        let id: String
        let icon: String
        let placement: String
        let pickerTitle: String
        let change: String
        let value: String
        let options: [ToolbarPickerOption]
    }

    struct EmptyOverlay: Equatable {
        enum Kind: Equatable {
            case search(query: String)
            case loading(text: String)
            case unavailable(title: String, icon: String, description: String?, buttonTitle: String?, buttonMsg: LuauValue?)
        }
        let kind: Kind
    }

    private(set) var isList = true
    private(set) var search: SearchConfig?
    private(set) var menus: [ToolbarMenu] = []
    private(set) var emptyOverlay: EmptyOverlay?

    func update(isList: Bool, search: SearchConfig?, menus: [ToolbarMenu], emptyOverlay: EmptyOverlay?) {
        if self.isList != isList { self.isList = isList }
        if self.search != search { self.search = search }
        if self.menus != menus { self.menus = menus }
        if self.emptyOverlay != emptyOverlay { self.emptyOverlay = emptyOverlay }
    }
}

/// Hosts a MoonFrame `Workspace` with a pure UIKit `UITableView` when its root
/// is `ui.list` (and transparently falls back to `MoonCanvas` for non-list roots
/// or script errors during live reload).
struct MoonListHost: View {
    let workspace: Workspace
    let provider: (any MoonListProvider)?
    let openRoute: (LuauValue) -> Void

    @State private var chrome = MoonListChrome()
    @State private var query = ""
    @State private var echoes = SearchEchoes()
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if chrome.isList {
                MoonTableRepresentable(
                    workspace: workspace,
                    provider: provider,
                    chrome: chrome,
                    openRoute: openRoute
                )
                .equatable()
                .ignoresSafeArea()
                .overlay { overlayView }
            } else {
                MoonCanvas()
                    .environment(workspace)
            }
        }
        .searchable(
            text: $query,
            placement: .navigationBarDrawer(displayMode: .always),
            prompt: chrome.search?.prompt ?? "Search"
        )
        .onChange(of: query) { _, next in
            guard let search = chrome.search, echoes.edited(to: next, published: search.value) else { return }
            let change = search.change
            workspace.send(.fields(["msg": .string(change), "value": .string(next)]), to: Workspace.shell)
        }
        .onChange(of: chrome.search?.value) { _, external in
            if let external, !echoes.returned(external), external != query { query = external }
        }
        .onChange(of: scenePhase, initial: true) { _, phase in
            let next = switch phase {
            case .background: "background"
            case .inactive: "inactive"
            default: "active"
            }
            if workspace.context.phase != next { workspace.context.phase = next }
        }
        .toolbar {
            ForEach(chrome.menus) { menu in
                ToolbarItem(placement: menu.placement == "trailing" ? .topBarTrailing : .topBarLeading) {
                    Menu {
                        Picker(menu.pickerTitle, selection: Binding(
                            get: { menu.value },
                            set: { value in
                                workspace.send(.fields(["msg": .string(menu.change), "value": .string(value)]), to: Workspace.shell)
                            }
                        )) {
                            ForEach(menu.options) { opt in
                                if let icon = opt.icon {
                                    Label(opt.label, systemImage: icon).tag(opt.value)
                                } else {
                                    Text(opt.label).tag(opt.value)
                                }
                            }
                        }
                    } label: {
                        Image(systemName: menu.icon)
                    }
                    .accessibilityLabel(menu.pickerTitle)
                }
            }
        }
    }

    @ViewBuilder
    private var overlayView: some View {
        if let overlay = chrome.emptyOverlay {
            switch overlay.kind {
            case let .search(text):
                ContentUnavailableView.search(text: text)
            case let .loading(text):
                HStack(spacing: 8) {
                    ProgressView()
                    Text(text).foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
            case let .unavailable(title, icon, description, buttonTitle, buttonMsg):
                ContentUnavailableView {
                    Label(title, systemImage: icon)
                } description: {
                    if let description { Text(description) }
                } actions: {
                    if let buttonTitle, let buttonMsg {
                        Button(buttonTitle) {
                            workspace.send(buttonMsg, to: Workspace.shell)
                        }
                        .buttonStyle(.borderedProminent)
                    }
                }
            }
        }
    }
}

/// The search texts sent to Luau that it has not answered yet. Its answer to
/// an earlier one arrives while the person types on, and must not replace
/// the letters typed since.
struct SearchEchoes {
    private var pending: [String] = []

    /// The field now holds `text`: whether to send it. Compared with the
    /// last text sent rather than with what Luau still shows, so a letter
    /// typed and deleted before the answer sends the deletion too.
    mutating func edited(to text: String, published: String) -> Bool {
        guard text != pending.last ?? published else { return false }
        pending.append(text)
        return true
    }

    /// Whether `text` answers a text sent, rather than being Luau's own.
    /// Answers come in order, so those sent before it are answered too.
    /// Luau's own text replaces the field, so nothing is left to protect.
    mutating func returned(_ text: String) -> Bool {
        guard let index = pending.firstIndex(of: text) else {
            pending = []
            return false
        }
        pending.removeSubrange(...index)
        return true
    }
}

private struct MoonTableRepresentable: UIViewControllerRepresentable, Equatable {
    let workspace: Workspace
    let provider: (any MoonListProvider)?
    let chrome: MoonListChrome
    let openRoute: (LuauValue) -> Void

    nonisolated static func == (lhs: MoonTableRepresentable, rhs: MoonTableRepresentable) -> Bool {
        ObjectIdentifier(lhs.workspace) == ObjectIdentifier(rhs.workspace)
    }

    func makeUIViewController(context: Context) -> MoonTableController {
        let controller = MoonTableController(workspace: workspace, provider: provider, chrome: chrome)
        controller.openRoute = openRoute
        controller.loadViewIfNeeded()
        return controller
    }

    func updateUIViewController(_ controller: MoonTableController, context: Context) {
        controller.openRoute = openRoute
    }
}

/// Pure UIKit `UITableView` controller that renders a MoonFrame `Workspace`'s
/// `ui.list` tree directly with cached layouts, single-pass `MoonNodeCell`
/// drawing, `HomeIndexStrip`, and off-SwiftUI observation (`ModelFollower`).
@MainActor
final class MoonTableController: UIViewController, UITableViewDelegate {
    private static let hostedID = "MoonHostedCell"

    private struct SectionSpec {
        let key: String
        let title: String
        let countText: String?
        let edgeLetter: String?
        let edgeDots: [String]
        let rowIDs: [String]
        let lazyFunction: Int?
        let staticNodes: [Node]
    }

    private struct RowSpec {
        let sectionKey: String
        let index: Int
        let lazyFunction: Int?
        let staticNode: Node?
    }

    let workspace: Workspace
    private weak var provider: (any MoonListProvider)?
    private let chrome: MoonListChrome
    var openRoute: (LuauValue) -> Void = { _ in }

    let table = UITableView(frame: .zero, style: .insetGrouped)
    private let strip = HomeIndexStrip()
    private var dataSource: UITableViewDiffableDataSource<String, String>?
    private let follower = ModelFollower()

    private var sections: [SectionSpec] = []
    private var rowsByID: [String: RowSpec] = [:]
    private var unseparated = Set<String>()
    private var lastTreeDigest: Int = 0
    private var lastGeneration: Int = -1
    private var refreshMessage: String?

    /// Cached heights keyed by row ID for the current generation & width so
    /// scrolling avoids re-computing heights without duplicating `Workspace.parts`.
    private var heightCache: [String: CGFloat] = [:]
    private var heightCacheWidth: CGFloat = 0
    private var lastNativeByID: [String: Bool] = [:]
    private var currentStyle: MoonNodeStyle?
    private var styleStylesheet: Stylesheet?
    private var lastOffsetY: CGFloat = 0

    init(workspace: Workspace, provider: (any MoonListProvider)?, chrome: MoonListChrome) {
        self.workspace = workspace
        self.provider = provider
        self.chrome = chrome
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func loadView() {
        let root = UIView()
        root.addSubview(table)
        root.addSubview(strip)
        view = root
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        table.delegate = self
        table.separatorStyle = .none
        table.keyboardDismissMode = .onDrag
        table.sectionHeaderTopPadding = 8
        table.register(MoonNodeCell.self, forCellReuseIdentifier: MoonNodeCell.reuseID)
        table.register(UITableViewCell.self, forCellReuseIdentifier: Self.hostedID)
        table.register(GitHubSectionHeaderView.self, forHeaderFooterViewReuseIdentifier: GitHubSectionHeaderView.reuseID)

        let refresh = UIRefreshControl()
        refresh.addTarget(self, action: #selector(pulledRefresh(_:)), for: .valueChanged)
        table.refreshControl = refresh

        let source = UITableViewDiffableDataSource<String, String>(tableView: table) { [unowned self] table, indexPath, id in
            makeCell(table, indexPath, id)
        }
        source.defaultRowAnimation = .fade
        dataSource = source

        strip.jump = { [unowned self] target in jump(to: target) }

        follower.follow(table)
        follower.read = { [weak self] in
            guard let self else { return }
            self.provider?.settleIfNeeded()
            self.readModel()
        }
        provider?.isScrolling = { [weak self] in self?.follower.isScrolling() ?? false }

        table.registerForTraitChanges([
            UITraitPreferredContentSizeCategory.self, UITraitUserInterfaceStyle.self,
            UITraitAccessibilityContrast.self, UITraitDisplayScale.self,
        ]) { [weak self] (_: UITableView, _) in
            self?.syncContext()
            self?.restyle()
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        table.frame = view.bounds
        syncContext()
        let inset = table.adjustedContentInset
        let top = inset.top + 24, bottom = inset.bottom + 24
        strip.frame = CGRect(
            x: view.bounds.width - HomeIndexStrip.width - 2, y: top,
            width: HomeIndexStrip.width, height: max(view.bounds.height - top - bottom, 0)
        )
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        claimBars(for: table)
        syncContext()
        provider?.resume()
        follower.resume()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        follower.pause()
        provider?.pause()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        follower.pause()
        provider?.pause()
    }

    override func didMove(toParent parent: UIViewController?) {
        super.didMove(toParent: parent)
        claimBars(for: table)
    }

    private func syncContext() {
        var ctx = workspace.context
        let dark = table.traitCollection.userInterfaceStyle == .dark
        if ctx.dark != dark { ctx.dark = dark }
        if view.bounds.width > 0 {
            let w = Double(view.bounds.width.rounded())
            let h = Double(view.bounds.height.rounded())
            if abs(ctx.width - w) > 1 { ctx.width = w }
            if abs(ctx.height - h) > 1 { ctx.height = h }
        }
        if workspace.context != ctx { workspace.context = ctx }
    }

    private var style: MoonNodeStyle {
        let sheet = workspace.stylesheet
        if let currentStyle, styleStylesheet == sheet { return currentStyle }
        let made = MoonNodeStyle(traits: table.traitCollection, stylesheet: sheet)
        currentStyle = made
        styleStylesheet = sheet
        return made
    }

    private func restyle() {
        currentStyle = nil
        heightCache.removeAll(keepingCapacity: true)
        guard let dataSource else { return }
        var snapshot = dataSource.snapshot()
        snapshot.reloadItems(snapshot.itemIdentifiers)
        dataSource.apply(snapshot, animatingDifferences: false)
    }

    // MARK: - Reading MoonKit.Workspace

    private func readModel() {
        guard isViewLoaded else { return }
        let drawing = workspace.drawing(of: Workspace.shell)
        let tree = drawing.tree
        let generation = drawing.generation
        let hasProblems = !workspace.problems.isEmpty

        guard !hasProblems, let tree, tree.kind == .list else {
            chrome.update(isList: false, search: nil, menus: [], emptyOverlay: nil)
            return
        }

        // Fast path: identical tree and generation -> zero work.
        if tree.digest == lastTreeDigest, generation == lastGeneration, (dataSource?.snapshot().numberOfItems ?? 0) > 0 {
            return
        }
        if lastGeneration != generation {
            heightCache.removeAll(keepingCapacity: true)
        }
        lastTreeDigest = tree.digest
        lastGeneration = generation

        refreshMessage = tree.string("refresh")
        if tree.props["refreshing"] == .bool(false), table.refreshControl?.isRefreshing == true {
            table.refreshControl?.endRefreshing()
        }

        // Publish chrome (search, toolbar sort menu, empty/loading overlay).
        chrome.update(
            isList: true,
            search: Self.parseSearch(tree),
            menus: Self.parseToolbarMenus(tree),
            emptyOverlay: Self.parseOverlay(tree)
        )

        // Parse sections from ui.list children.
        var nextSections: [SectionSpec] = []
        var nextRows: [String: RowSpec] = [:]
        var nextUnseparated = Set<String>()

        for (secIdx, child) in tree.children.enumerated() where child.kind == .section {
            let secKey = child.identity(at: secIdx)
            let (title, countText) = Self.parseHeader(child)
            var edgeLetter: String?
            var edgeDots: [String] = []
            if case .table(_, let edge)? = child.props["edge"] {
                edgeLetter = edge["letter"]?.string
                    ?? title.first.map { String($0).uppercased() }
                edgeDots = (edge["dots"]?.array ?? []).compactMap(\.string)
            }

            var rowIDs: [String] = []
            if let lazy = child.lazyRows {
                rowIDs.reserveCapacity(lazy.count)
                for idx in 0..<lazy.count {
                    let rowID = "\(secKey)/\(idx)"
                    rowIDs.append(rowID)
                    nextRows[rowID] = RowSpec(sectionKey: secKey, index: idx, lazyFunction: lazy.function, staticNode: nil)
                }
            } else {
                rowIDs.reserveCapacity(child.children.count)
                for (idx, rowNode) in child.children.enumerated() {
                    let rowID = "\(secKey)/static/\(rowNode.identity(at: idx))"
                    rowIDs.append(rowID)
                    nextRows[rowID] = RowSpec(sectionKey: secKey, index: idx, lazyFunction: nil, staticNode: rowNode)
                }
            }
            if let last = rowIDs.last { nextUnseparated.insert(last) }
            nextSections.append(SectionSpec(
                key: secKey,
                title: title,
                countText: countText,
                edgeLetter: edgeLetter,
                edgeDots: edgeDots,
                rowIDs: rowIDs,
                lazyFunction: child.lazyRows?.function,
                staticNodes: child.children
            ))
        }

        let oldArrangement = sections.map { ($0.key, $0.rowIDs) }
        let newArrangement = nextSections.map { ($0.key, $0.rowIDs) }
        let rearranged = oldArrangement.count != newArrangement.count
            || zip(oldArrangement, newArrangement).contains { $0.0 != $1.0 || $0.1 != $1.1 }

        sections = nextSections
        rowsByID = nextRows
        unseparated = nextUnseparated

        guard let dataSource else { return }
        if rearranged || dataSource.snapshot().numberOfSections == 0 {
            var snapshot = NSDiffableDataSourceSnapshot<String, String>()
            for sec in sections {
                snapshot.appendSections([sec.key])
                snapshot.appendItems(sec.rowIDs, toSection: sec.key)
            }
            // A row's identifier is its place in its section, so one that
            // stays may now stand for another item.
            let shown = Set(dataSource.snapshot().itemIdentifiers)
            let visible = Set((table.indexPathsForVisibleRows ?? []).compactMap(dataSource.itemIdentifier))
            var reloadIDs: [String] = []
            var reconfigureIDs: [String] = []
            for id in snapshot.itemIdentifiers where shown.contains(id) {
                if visible.contains(id), lastNativeByID[id] != (rowNode(for: id).map(MoonNodeLayout.canRenderNatively) ?? true) {
                    reloadIDs.append(id)
                } else {
                    reconfigureIDs.append(id)
                }
            }
            snapshot.reloadItems(reloadIDs)
            snapshot.reconfigureItems(reconfigureIDs)
            heightCache.removeAll(keepingCapacity: true)
            dataSource.apply(snapshot, animatingDifferences: false)
        } else {
            // Only visible rows need redraw on generation bump; off-screen rows
            // will lazily read from the new generation when scrolled in.
            var reloadIDs: [String] = []
            var reconfigureIDs: [String] = []
            for ip in table.indexPathsForVisibleRows ?? [] {
                guard let id = dataSource.itemIdentifier(for: ip) else { continue }
                let node = rowNode(for: id)
                let isNative = node.map(MoonNodeLayout.canRenderNatively) ?? true
                if lastNativeByID[id] != isNative {
                    reloadIDs.append(id)
                } else {
                    reconfigureIDs.append(id)
                }
            }
            if !reloadIDs.isEmpty || !reconfigureIDs.isEmpty {
                var snapshot = dataSource.snapshot()
                if !reloadIDs.isEmpty { snapshot.reloadItems(reloadIDs) }
                if !reconfigureIDs.isEmpty { snapshot.reconfigureItems(reconfigureIDs) }
                dataSource.apply(snapshot, animatingDifferences: false)
                table.performBatchUpdates(nil)
            }
        }

        // Update edge index strip.
        let showEdge = tree.flag("edge")
        let edgeParts: [EdgeIndex.Part] = showEdge ? sections.compactMap { sec in
            guard let letter = sec.edgeLetter, !sec.rowIDs.isEmpty else { return nil }
            let rows = sec.rowIDs.enumerated().map { idx, id -> (String, Home.AgentStatus) in
                let dotColor = idx < sec.edgeDots.count ? sec.edgeDots[idx] : "secondary"
                return (id, Self.edgeStatus(dotColor))
            }
            return EdgeIndex.Part(target: sec.key, title: letter, rows: rows)
        } : []
        strip.isHidden = edgeParts.isEmpty
        if !edgeParts.isEmpty { strip.show(edgeParts) }

        // Update visible section headers.
        for index in 0..<table.numberOfSections {
            guard let header = table.headerView(forSection: index) as? GitHubSectionHeaderView,
                  sections.indices.contains(index) else { continue }
            let sec = sections[index]
            showHeader(header, sec)
        }
    }

    /// Evaluates a row's `MoonKit.Node` lazily (`Workspace.part` already caches
    /// nodes per generation inside `MoonKit`).
    private func rowNode(for id: String) -> Node? {
        guard let spec = rowsByID[id] else { return nil }
        if let staticNode = spec.staticNode { return staticNode }
        if let fn = spec.lazyFunction {
            return workspace.part(fn, key: .number(Double(spec.index + 1)), of: Workspace.shell)
        }
        return nil
    }

    private func rowWidth() -> CGFloat {
        let w = table.bounds.width > 0 ? table.bounds.width : 393
        return max(w - table.layoutMargins.left - table.layoutMargins.right, 200)
    }

    // MARK: - Cells & Delegate

    private func makeCell(_ table: UITableView, _ indexPath: IndexPath, _ id: String) -> UITableViewCell {
        guard let node = rowNode(for: id) else {
            return table.dequeueReusableCell(withIdentifier: Self.hostedID, for: indexPath)
        }
        let native = MoonNodeLayout.canRenderNatively(node)
        lastNativeByID[id] = native
        if native {
            let cell = table.dequeueReusableCell(withIdentifier: MoonNodeCell.reuseID, for: indexPath)
            let layout = style.layout(for: node, width: rowWidth())
            (cell as? MoonNodeCell)?.show(layout, style: style, last: unseparated.contains(id))
            cell.selectionStyle = layout.route != nil ? .default : .none
            return cell
        }
        let cell = table.dequeueReusableCell(withIdentifier: Self.hostedID, for: indexPath)
        // Non-native interactive row (e.g. from a live-reloaded script): fall
        // back to MoonCanvas so all MoonUI controls work seamlessly.
        Task { @MainActor [weak self] in
            self?.chrome.update(isList: false, search: nil, menus: [], emptyOverlay: nil)
        }
        return cell
    }

    func tableView(_ tableView: UITableView, heightForRowAt indexPath: IndexPath) -> CGFloat {
        let w = rowWidth()
        if abs(w - heightCacheWidth) > 0.5 {
            heightCacheWidth = w
            heightCache.removeAll(keepingCapacity: true)
        }
        guard let id = dataSource?.itemIdentifier(for: indexPath) else { return UITableView.automaticDimension }
        if let cached = heightCache[id] { return cached }
        guard let node = rowNode(for: id), MoonNodeLayout.canRenderNatively(node) else {
            return UITableView.automaticDimension
        }
        let h = style.layout(for: node, width: w).height
        heightCache[id] = h
        return h
    }

    func tableView(_ tableView: UITableView, estimatedHeightForRowAt indexPath: IndexPath) -> CGFloat {
        guard let id = dataSource?.itemIdentifier(for: indexPath) else { return 108 }
        return heightCache[id] ?? 108
    }

    func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        guard sections.indices.contains(section), !sections[section].title.isEmpty else { return 8 }
        return 28
    }

    func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        guard sections.indices.contains(section), !sections[section].title.isEmpty else { return nil }
        guard let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: GitHubSectionHeaderView.reuseID) as? GitHubSectionHeaderView else {
            return nil
        }
        showHeader(header, sections[section])
        return header
    }

    private func showHeader(_ header: GitHubSectionHeaderView, _ sec: SectionSpec) {
        if let countText = sec.countText {
            let parts = countText.split(separator: " ")
            if parts.count == 3, parts[1] == "of", let shown = Int(parts[0]), let total = Int(parts[2]) {
                header.show(title: sec.title, shown: shown, total: total)
                return
            }
        }
        header.show(title: sec.title, shown: sec.rowIDs.count, total: sec.rowIDs.count)
    }

    func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool {
        guard let id = dataSource?.itemIdentifier(for: indexPath), let node = rowNode(for: id) else { return false }
        return node.kind == .link && node.props["route"] != nil
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard let id = dataSource?.itemIdentifier(for: indexPath), let node = rowNode(for: id),
              node.kind == .link, let route = node.props["route"] else { return }
        openRoute(route)
    }

    func tableView(
        _ tableView: UITableView,
        contextMenuConfigurationForRowAt indexPath: IndexPath,
        point: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let id = dataSource?.itemIdentifier(for: indexPath), let node = rowNode(for: id) else { return nil }
        let items = node.elements("context").isEmpty ? (node.children.first?.elements("context") ?? []) : node.elements("context")
        guard !items.isEmpty else { return nil }
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            guard let self else { return nil }
            var actions: [UIAction] = []
            for item in items {
                switch item.kind {
                case .button:
                    let title = item.text ?? ""
                    let icon = item.string("icon").flatMap { UIImage(systemName: $0) }
                    let msg = item.props["msg"]
                    let to = item.string("to") ?? Workspace.shell
                    actions.append(UIAction(title: title, image: icon) { [weak self] _ in
                        if let msg { self?.workspace.send(msg, to: to) }
                    })
                case .share:
                    if let urlString = item.string("url"), let url = URL(string: urlString) {
                        let title = item.text ?? "Share"
                        actions.append(UIAction(title: title, image: UIImage(systemName: "square.and.arrow.up")) { [weak self] _ in
                            self?.presentShare(url, from: indexPath)
                        })
                    }
                default:
                    break
                }
            }
            return UIMenu(children: actions)
        }
    }

    func tableView(
        _ tableView: UITableView,
        trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath
    ) -> UISwipeActionsConfiguration? {
        guard let id = dataSource?.itemIdentifier(for: indexPath), let node = rowNode(for: id) else { return nil }
        let items = node.elements("swipe").isEmpty ? (node.children.first?.elements("swipe") ?? []) : node.elements("swipe")
        guard !items.isEmpty else { return nil }
        let actions: [UIContextualAction] = items.compactMap { item in
            guard item.kind == .button, let msg = item.props["msg"] else { return nil }
            let to = item.string("to") ?? Workspace.shell
            let action = UIContextualAction(style: .normal, title: item.text ?? "") { [weak self] _, _, done in
                self?.workspace.send(msg, to: to)
                done(true)
            }
            if let icon = item.string("icon") { action.image = UIImage(systemName: icon) }
            action.backgroundColor = .systemBlue
            return action
        }
        guard !actions.isEmpty else { return nil }
        return UISwipeActionsConfiguration(actions: actions)
    }

    private func presentShare(_ url: URL, from indexPath: IndexPath) {
        let sheet = UIActivityViewController(activityItems: [url], applicationActivities: nil)
        if let popover = sheet.popoverPresentationController {
            if let cell = table.cellForRow(at: indexPath) {
                popover.sourceView = cell
                popover.sourceRect = cell.bounds
            } else {
                popover.sourceView = view
                popover.sourceRect = CGRect(x: view.bounds.midX, y: view.bounds.midY, width: 1, height: 1)
            }
        }
        present(sheet, animated: true)
    }

    private func jump(to target: String) {
        guard let dataSource else { return }
        let snapshot = dataSource.snapshot()
        let top: CGFloat
        if let secIndex = snapshot.indexOfSection(target) {
            top = table.rectForHeader(inSection: secIndex).minY - 8
        } else if let ip = dataSource.indexPath(for: target) {
            top = ip.row == 0 ? table.rectForHeader(inSection: ip.section).minY - 8 : table.rectForRow(at: ip).minY
        } else {
            return
        }
        let inset = table.adjustedContentInset
        let lowest = -inset.top
        let highest = max(lowest, table.contentSize.height + inset.bottom - table.bounds.height)
        table.setContentOffset(CGPoint(x: table.contentOffset.x, y: min(max(top - inset.top, lowest), highest)), animated: false)
    }

    @objc private func pulledRefresh(_ control: UIRefreshControl) {
        if let msg = refreshMessage {
            workspace.send(.string(msg), to: Workspace.shell)
        } else {
            control.endRefreshing()
        }
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        let y = scrollView.contentOffset.y
        if scrollView.isTracking || scrollView.isDragging || scrollView.isDecelerating || abs(y - lastOffsetY) > 0.5 {
            lastOffsetY = y
            follower.scrolled()
        }
    }

    // MARK: - Parsing ui.list metadata

    private static func parseSearch(_ list: Node) -> MoonListChrome.SearchConfig? {
        guard case .table(_, let fields)? = list.props["search"],
              let change = fields["change"]?.string else { return nil }
        return MoonListChrome.SearchConfig(
            change: change,
            prompt: fields["prompt"]?.string ?? "Search",
            value: fields["value"]?.string ?? ""
        )
    }

    private static func parseToolbarMenus(_ list: Node) -> [MoonListChrome.ToolbarMenu] {
        list.elements("toolbar").enumerated().compactMap { idx, item in
            guard item.kind == .menu, let picker = item.children.first(where: { $0.kind == .picker }),
                  let change = picker.string("change") else { return nil }
            let options: [MoonListChrome.ToolbarPickerOption] = (picker.props["options"]?.array ?? []).compactMap { opt in
                guard let value = opt["value"]?.string, let label = opt["label"]?.string else { return nil }
                return MoonListChrome.ToolbarPickerOption(value: value, label: label, icon: opt["icon"]?.string)
            }
            return MoonListChrome.ToolbarMenu(
                id: item.identity(at: idx),
                icon: item.string("icon") ?? "ellipsis.circle",
                placement: item.string("place") ?? "leading",
                pickerTitle: picker.text ?? "Sort",
                change: change,
                value: picker.string("value") ?? "",
                options: options
            )
        }
    }

    private static func parseOverlay(_ list: Node) -> MoonListChrome.EmptyOverlay? {
        guard let overlay = list.overlay("overlay"), let first = overlay.content.first else { return nil }
        if first.kind == .unavailable {
            if first.string("variant") == "search" {
                return MoonListChrome.EmptyOverlay(kind: .search(query: first.string("query") ?? ""))
            }
            let button = first.children.first { $0.kind == .button }
            return MoonListChrome.EmptyOverlay(kind: .unavailable(
                title: first.text ?? "",
                icon: first.string("icon") ?? "questionmark.circle",
                description: first.string("description"),
                buttonTitle: button?.text,
                buttonMsg: button?.props["msg"]
            ))
        }
        if first.kind == .row, first.children.contains(where: { $0.kind == .progress }) {
            let text = first.children.first(where: { $0.kind == .text })?.text ?? "Loading…"
            return MoonListChrome.EmptyOverlay(kind: .loading(text: text))
        }
        return nil
    }

    private static func parseHeader(_ section: Node) -> (title: String, countText: String?) {
        if let header = section.elements("header").first {
            let texts = header.children.compactMap { $0.kind == .text ? $0.text : nil }
            if let first = texts.first {
                return (first, texts.count > 1 ? texts.last : nil)
            }
        }
        return (section.string("title") ?? "", nil)
    }

    private static func edgeStatus(_ color: String) -> Home.AgentStatus {
        switch color {
        case "red", "danger", "orange": .blocked
        case "yellow", "warning": .working
        case "green", "teal", "success": .done
        default: .idle
        }
    }
}
