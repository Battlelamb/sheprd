import Observation
import SheprdGitHub
import SheprdRemoteCore
import SwiftUI
import UIKit

/// UIKit table controller for the Pull Requests tab (`PullRequestsList`).
@MainActor
final class PullRequestsTableController: UIViewController, UITableViewDelegate {
    struct Actions {
        var openPullRequest: (PullRequestRoute) -> Void = { _ in }
        var openWorkspace: (WorkspaceKey) -> Void = { _ in }
        var openURL: (URL) -> Void = { _ in }
        var refresh: () async -> Void = {}
    }

    struct Config: Equatable {
        var query: String
        var sort: PullRequestSort
        var filter: PullRequestFilter
    }

    private struct SectionModel: Equatable {
        let id: String
        let title: String
        let shown: Int
        let total: Int
        let rowIDs: [String]
    }

    var actions = Actions()
    let model: AppModel
    let table = UITableView(frame: .zero, style: .insetGrouped)
    private let strip = HomeIndexStrip()
    private let follower = ModelFollower()
    private var dataSource: UITableViewDiffableDataSource<String, String>?
    private var config = Config(query: "", sort: .updated, filter: PullRequestFilter())
    private var currentStyle: GitHubRowStyle?
    private var sections: [SectionModel] = []
    private var rowsByID: [String: PullRequestRowData] = [:]
    private var unseparated: Set<String> = []
    private var cachedHeights: [String: CGFloat] = [:]
    private var heightCacheWidth: CGFloat = 0

    private static let indexedFrom = 12
    private static let warningSection = "pulls/warning"
    private static let warningRow = "pulls/warning/row"

    init(model: AppModel) {
        self.model = model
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
        table.sectionFooterHeight = 14
        table.estimatedSectionFooterHeight = 14
        table.keyboardDismissMode = .onDrag
        table.register(PullRequestRowCell.self, forCellReuseIdentifier: PullRequestRowCell.reuseID)
        table.register(GitHubWarningCell.self, forCellReuseIdentifier: GitHubWarningCell.reuseID)
        table.register(GitHubSectionHeaderView.self, forHeaderFooterViewReuseIdentifier: GitHubSectionHeaderView.reuseID)

        let refreshControl = UIRefreshControl()
        refreshControl.addTarget(self, action: #selector(pulledRefresh(_:)), for: .valueChanged)
        table.refreshControl = refreshControl

        let source = UITableViewDiffableDataSource<String, String>(tableView: table) { [unowned self] table, indexPath, id in
            if id == Self.warningRow {
                return table.dequeueReusableCell(withIdentifier: GitHubWarningCell.reuseID, for: indexPath)
            }
            let cell = table.dequeueReusableCell(withIdentifier: PullRequestRowCell.reuseID, for: indexPath)
            if let prCell = cell as? PullRequestRowCell, let row = rowsByID[id] {
                prCell.show(row, style: style, last: unseparated.contains(id))
            }
            return cell
        }
        source.defaultRowAnimation = .fade
        dataSource = source

        strip.jump = { [weak self] target in self?.jump(to: target) }
        follower.follow(table)
        follower.read = { [weak self] in self?.readModel() }

        table.registerForTraitChanges([
            UITraitPreferredContentSizeCategory.self, UITraitUserInterfaceStyle.self,
            UITraitAccessibilityContrast.self, UITraitDisplayScale.self,
        ]) { [weak self] (_: UITableView, _) in
            self?.restyle()
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        table.frame = view.bounds
        let inset = table.adjustedContentInset
        let top = inset.top + 24
        let bottom = inset.bottom + 24
        strip.frame = CGRect(
            x: view.bounds.width - HomeIndexStrip.width - 2,
            y: top,
            width: HomeIndexStrip.width,
            height: max(view.bounds.height - top - bottom, 0)
        )
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        claimBars(for: table)
        follower.resume()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        follower.pause()
    }

    override func didMove(toParent parent: UIViewController?) {
        super.didMove(toParent: parent)
        claimBars(for: table)
    }

    func configure(_ next: Config) {
        guard next != config else { return }
        config = next
        follower.changed()
    }

    // MARK: Model reading

    private var style: GitHubRowStyle {
        if let currentStyle { return currentStyle }
        let style = GitHubRowStyle(traits: table.traitCollection)
        currentStyle = style
        return style
    }

    private func readModel() {
        guard isViewLoaded else { return }
        let direct = GitHubDirect.shared
        let lists = direct.lists.lists?.filtered(config.filter).matching(config.query).sorted(config.sort)
        let failed: Bool = if case .failed = direct.lists { true } else { false }
        let computers: [ComputerWorkspaces] = {
            #if DEBUG
            if GitHubSample.enabled { return GitHubSample.computers }
            #endif
            return model.fleet.computerWorkspaces
        }()
        let now = Date.now

        var nextSections: [SectionModel] = []
        var nextRows: [String: PullRequestRowData] = [:]
        var nextUnseparated: Set<String> = []
        var indexParts: [EdgeIndex.Part] = []

        if let lists {
            if failed {
                nextSections.append(SectionModel(id: Self.warningSection, title: "", shown: 0, total: 0, rowIDs: [Self.warningRow]))
            }
            if !lists.reviewRequested.isEmpty {
                let ids = lists.reviewRequested.map { "pulls/requested/\($0.id)" }
                for (pull, id) in zip(lists.reviewRequested, ids) {
                    let places = ComputerWorkspaces.places(of: pull, in: computers)
                    nextRows[id] = PullRequestRowData.make(id: id, pull: pull, showsAuthor: true, places: places, now: now)
                }
                if let last = ids.last { nextUnseparated.insert(last) }
                nextSections.append(SectionModel(
                    id: "pulls/requested", title: "Review requested",
                    shown: lists.reviewRequested.count, total: lists.reviewRequestedTotal, rowIDs: ids
                ))
                indexParts.append(EdgeIndex.Part(
                    target: "pulls/requested", title: "Review requested",
                    rows: zip(ids, lists.reviewRequested).map { ($0, Self.dot($1)) }
                ))
            }
            if !lists.mine.isEmpty {
                let ids = lists.mine.map { "pulls/mine/\($0.id)" }
                for (pull, id) in zip(lists.mine, ids) {
                    let places = ComputerWorkspaces.places(of: pull, in: computers)
                    nextRows[id] = PullRequestRowData.make(id: id, pull: pull, showsAuthor: false, places: places, now: now)
                }
                if let last = ids.last { nextUnseparated.insert(last) }
                nextSections.append(SectionModel(
                    id: "pulls/mine", title: "Mine",
                    shown: lists.mine.count, total: lists.mineTotal, rowIDs: ids
                ))
                indexParts.append(EdgeIndex.Part(
                    target: "pulls/mine", title: "Mine",
                    rows: zip(ids, lists.mine).map { ($0, Self.dot($1)) }
                ))
            }
        }

        let oldRows = rowsByID
        var changedIDs: [String] = []
        for (id, row) in nextRows {
            if let old = oldRows[id], old != row {
                changedIDs.append(id)
                cachedHeights.removeValue(forKey: id)
            }
        }
        let rearranged = nextSections != sections
        sections = nextSections
        rowsByID = nextRows
        unseparated = nextUnseparated

        guard let dataSource else { return }
        if rearranged || dataSource.snapshot().numberOfSections == 0 {
            var snapshot = NSDiffableDataSourceSnapshot<String, String>()
            for sec in sections {
                snapshot.appendSections([sec.id])
                snapshot.appendItems(sec.rowIDs, toSection: sec.id)
            }
            let present = Set(snapshot.itemIdentifiers)
            snapshot.reconfigureItems(changedIDs.filter(present.contains))
            dataSource.apply(snapshot, animatingDifferences: table.window != nil && !UIAccessibility.isReduceMotionEnabled)
        } else if !changedIDs.isEmpty {
            var snapshot = dataSource.snapshot()
            snapshot.reconfigureItems(changedIDs)
            dataSource.apply(snapshot, animatingDifferences: false)
        }

        let totalShown = (lists?.mine.count ?? 0) + (lists?.reviewRequested.count ?? 0)
        strip.isHidden = totalShown < Self.indexedFrom
        if !strip.isHidden { strip.show(indexParts) }
    }

    private func restyle() {
        currentStyle = nil
        cachedHeights.removeAll()
        guard let dataSource else { return }
        var snapshot = dataSource.snapshot()
        snapshot.reloadItems(snapshot.itemIdentifiers)
        dataSource.applySnapshotUsingReloadData(snapshot)
    }

    private static func dot(_ pull: GitHubSearchPull) -> Home.AgentStatus {
        if pull.reviewDecision == .changesRequested || pull.checks.failing > 0 { return .blocked }
        if pull.checks.pending > 0 { return .working }
        if pull.reviewDecision == .approved { return .done }
        return .idle
    }

    // MARK: Heights & Delegate

    private func rowWidth() -> CGFloat {
        let margins = table.layoutMargins
        return max(table.bounds.width - margins.left - margins.right, 280)
    }

    private func height(for id: String) -> CGFloat {
        if id == Self.warningRow { return 48 }
        let width = rowWidth()
        if abs(width - heightCacheWidth) > 0.5 {
            cachedHeights.removeAll()
            heightCacheWidth = width
        }
        if let h = cachedHeights[id] { return h }
        guard let row = rowsByID[id] else { return 88 }
        let h = PullRequestRowCell.height(for: row, width: width, style: style)
        cachedHeights[id] = h
        return h
    }

    func tableView(_ tableView: UITableView, heightForRowAt indexPath: IndexPath) -> CGFloat {
        guard let id = dataSource?.itemIdentifier(for: indexPath) else { return 88 }
        return height(for: id)
    }

    func tableView(_ tableView: UITableView, estimatedHeightForRowAt indexPath: IndexPath) -> CGFloat {
        self.tableView(tableView, heightForRowAt: indexPath)
    }

    func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        guard sections.indices.contains(section), !sections[section].title.isEmpty else { return 0 }
        return 30
    }

    func tableView(_ tableView: UITableView, estimatedHeightForHeaderInSection section: Int) -> CGFloat {
        self.tableView(tableView, heightForHeaderInSection: section)
    }

    func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        guard sections.indices.contains(section), !sections[section].title.isEmpty else { return nil }
        guard let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: GitHubSectionHeaderView.reuseID) as? GitHubSectionHeaderView else { return nil }
        let sec = sections[section]
        header.show(title: sec.title, shown: sec.shown, total: sec.total)
        return header
    }

    func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool {
        dataSource?.itemIdentifier(for: indexPath) != Self.warningRow
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard let id = dataSource?.itemIdentifier(for: indexPath), let row = rowsByID[id] else { return }
        actions.openPullRequest(PullRequestRoute(row.pull))
    }

    func tableView(
        _ tableView: UITableView,
        contextMenuConfigurationForRowAt indexPath: IndexPath,
        point: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let id = dataSource?.itemIdentifier(for: indexPath), let row = rowsByID[id] else { return nil }
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            var items: [UIAction] = row.places.map { place in
                UIAction(
                    title: "Open Workspace on \(place.computer)",
                    image: UIImage(systemName: "laptopcomputer")
                ) { _ in
                    self?.actions.openWorkspace(WorkspaceKey(device: place.device, workspace: place.workspace))
                }
            }
            if let url = row.pull.url {
                items.append(UIAction(title: "Open on GitHub", image: UIImage(systemName: "safari")) { _ in
                    self?.actions.openURL(url)
                })
                items.append(UIAction(title: "Share", image: UIImage(systemName: "square.and.arrow.up")) { _ in
                    self?.presentShare(url, from: indexPath)
                })
            }
            return UIMenu(children: items)
        }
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
            if ip.row == 0 {
                top = table.rectForHeader(inSection: ip.section).minY - 8
            } else {
                top = table.rectForRow(at: ip).minY
            }
        } else {
            return
        }
        let inset = table.adjustedContentInset
        let lowest = -inset.top
        let highest = max(lowest, table.contentSize.height + inset.bottom - table.bounds.height)
        table.setContentOffset(CGPoint(x: table.contentOffset.x, y: min(max(top - inset.top, lowest), highest)), animated: false)
    }

    @objc private func pulledRefresh(_ control: UIRefreshControl) {
        Task { @MainActor in
            await actions.refresh()
            control.endRefreshing()
        }
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        follower.scrolled()
    }
}

/// UIKit table controller for the Issues tab (`IssuesList`).
@MainActor
final class IssuesTableController: UIViewController, UITableViewDelegate {
    struct Actions {
        var openIssue: (IssueRoute) -> Void = { _ in }
        var openWorkspace: (WorkspaceKey) -> Void = { _ in }
        var createWorktree: (GitHubSearchIssue) -> Void = { _ in }
        var openURL: (URL) -> Void = { _ in }
        var refresh: () async -> Void = {}
    }

    struct Config: Equatable {
        var query: String
        var sort: IssueSort
        var filter: IssueFilter
    }

    private struct SectionModel: Equatable {
        let id: String
        let title: String
        let shown: Int
        let total: Int
        let rowIDs: [String]
    }

    var actions = Actions()
    let model: AppModel
    let table = UITableView(frame: .zero, style: .insetGrouped)
    private let strip = HomeIndexStrip()
    private let follower = ModelFollower()
    private var dataSource: UITableViewDiffableDataSource<String, String>?
    private var config = Config(query: "", sort: .updated, filter: IssueFilter())
    private var currentStyle: GitHubRowStyle?
    private var sections: [SectionModel] = []
    private var rowsByID: [String: IssueRowData] = [:]
    private var unseparated: Set<String> = []
    private var cachedHeights: [String: CGFloat] = [:]
    private var heightCacheWidth: CGFloat = 0

    private static let indexedFrom = 12
    private static let warningSection = "issues/warning"
    private static let warningRow = "issues/warning/row"
    private static let listSection = "issues/list"

    init(model: AppModel) {
        self.model = model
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
        table.sectionFooterHeight = 14
        table.estimatedSectionFooterHeight = 14
        table.keyboardDismissMode = .onDrag
        table.register(IssueRowCell.self, forCellReuseIdentifier: IssueRowCell.reuseID)
        table.register(GitHubWarningCell.self, forCellReuseIdentifier: GitHubWarningCell.reuseID)
        table.register(GitHubSectionHeaderView.self, forHeaderFooterViewReuseIdentifier: GitHubSectionHeaderView.reuseID)

        let refreshControl = UIRefreshControl()
        refreshControl.addTarget(self, action: #selector(pulledRefresh(_:)), for: .valueChanged)
        table.refreshControl = refreshControl

        let source = UITableViewDiffableDataSource<String, String>(tableView: table) { [unowned self] table, indexPath, id in
            if id == Self.warningRow {
                return table.dequeueReusableCell(withIdentifier: GitHubWarningCell.reuseID, for: indexPath)
            }
            let cell = table.dequeueReusableCell(withIdentifier: IssueRowCell.reuseID, for: indexPath)
            if let issueCell = cell as? IssueRowCell, let row = rowsByID[id] {
                issueCell.show(row, style: style, last: unseparated.contains(id))
            }
            return cell
        }
        source.defaultRowAnimation = .fade
        dataSource = source

        strip.jump = { [weak self] target in self?.jump(to: target) }
        follower.follow(table)
        follower.read = { [weak self] in self?.readModel() }

        table.registerForTraitChanges([
            UITraitPreferredContentSizeCategory.self, UITraitUserInterfaceStyle.self,
            UITraitAccessibilityContrast.self, UITraitDisplayScale.self,
        ]) { [weak self] (_: UITableView, _) in
            self?.restyle()
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        table.frame = view.bounds
        let inset = table.adjustedContentInset
        let top = inset.top + 24
        let bottom = inset.bottom + 24
        strip.frame = CGRect(
            x: view.bounds.width - HomeIndexStrip.width - 2,
            y: top,
            width: HomeIndexStrip.width,
            height: max(view.bounds.height - top - bottom, 0)
        )
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        claimBars(for: table)
        follower.resume()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        follower.pause()
    }

    override func didMove(toParent parent: UIViewController?) {
        super.didMove(toParent: parent)
        claimBars(for: table)
    }

    func configure(_ next: Config) {
        guard next != config else { return }
        config = next
        follower.changed()
    }

    private var style: GitHubRowStyle {
        if let currentStyle { return currentStyle }
        let style = GitHubRowStyle(traits: table.traitCollection)
        currentStyle = style
        return style
    }

    private var sectionTitle: String {
        switch config.filter.scope {
        case .all: "Recent"
        case .assigned: "Assigned to me"
        case .created: "Created by me"
        }
    }

    private func readModel() {
        guard isViewLoaded else { return }
        let direct = GitHubDirect.shared
        let lists = direct.issueLists.lists?.filtered(config.filter).matching(config.query).sorted(config.sort)
        let failed: Bool = if case .failed = direct.issueLists { true } else { false }
        let computers: [ComputerWorkspaces] = {
            #if DEBUG
            if GitHubSample.enabled { return GitHubSample.computers }
            #endif
            return model.fleet.computerWorkspaces
        }()
        let now = Date.now

        var nextSections: [SectionModel] = []
        var nextRows: [String: IssueRowData] = [:]
        var nextUnseparated: Set<String> = []
        var indexParts: [EdgeIndex.Part] = []

        if let lists {
            if failed {
                nextSections.append(SectionModel(id: Self.warningSection, title: "", shown: 0, total: 0, rowIDs: [Self.warningRow]))
            }
            if !lists.items.isEmpty {
                let ids = lists.items.map { "issues/\($0.id)" }
                for (issue, id) in zip(lists.items, ids) {
                    let worktrees = IssueWorktrees(issue)
                    let places = worktrees.workspacePlaces(in: computers)
                    let repoComputers = worktrees.repoComputers(in: computers)
                    nextRows[id] = IssueRowData.make(id: id, issue: issue, places: places, repoComputers: repoComputers, now: now)
                }
                if let last = ids.last { nextUnseparated.insert(last) }
                nextSections.append(SectionModel(
                    id: Self.listSection, title: sectionTitle,
                    shown: lists.items.count, total: lists.total, rowIDs: ids
                ))
                indexParts.append(EdgeIndex.Part(
                    target: Self.listSection, title: sectionTitle,
                    rows: zip(ids, lists.items).map { ($0, $1.state == .open ? .idle : .done) }
                ))
            }
        }

        let oldRows = rowsByID
        var changedIDs: [String] = []
        for (id, row) in nextRows {
            if let old = oldRows[id], old != row {
                changedIDs.append(id)
                cachedHeights.removeValue(forKey: id)
            }
        }
        let rearranged = nextSections != sections
        sections = nextSections
        rowsByID = nextRows
        unseparated = nextUnseparated

        guard let dataSource else { return }
        if rearranged || dataSource.snapshot().numberOfSections == 0 {
            var snapshot = NSDiffableDataSourceSnapshot<String, String>()
            for sec in sections {
                snapshot.appendSections([sec.id])
                snapshot.appendItems(sec.rowIDs, toSection: sec.id)
            }
            let present = Set(snapshot.itemIdentifiers)
            snapshot.reconfigureItems(changedIDs.filter(present.contains))
            dataSource.apply(snapshot, animatingDifferences: table.window != nil && !UIAccessibility.isReduceMotionEnabled)
        } else if !changedIDs.isEmpty {
            var snapshot = dataSource.snapshot()
            snapshot.reconfigureItems(changedIDs)
            dataSource.apply(snapshot, animatingDifferences: false)
        }

        strip.isHidden = (lists?.items.count ?? 0) < Self.indexedFrom
        if !strip.isHidden { strip.show(indexParts) }
    }

    private func restyle() {
        currentStyle = nil
        cachedHeights.removeAll()
        guard let dataSource else { return }
        var snapshot = dataSource.snapshot()
        snapshot.reloadItems(snapshot.itemIdentifiers)
        dataSource.applySnapshotUsingReloadData(snapshot)
    }

    private func rowWidth() -> CGFloat {
        let margins = table.layoutMargins
        return max(table.bounds.width - margins.left - margins.right, 280)
    }

    private func height(for id: String) -> CGFloat {
        if id == Self.warningRow { return 48 }
        let width = rowWidth()
        if abs(width - heightCacheWidth) > 0.5 {
            cachedHeights.removeAll()
            heightCacheWidth = width
        }
        if let h = cachedHeights[id] { return h }
        guard let row = rowsByID[id] else { return 88 }
        let h = IssueRowCell.height(for: row, width: width, style: style)
        cachedHeights[id] = h
        return h
    }

    func tableView(_ tableView: UITableView, heightForRowAt indexPath: IndexPath) -> CGFloat {
        guard let id = dataSource?.itemIdentifier(for: indexPath) else { return 88 }
        return height(for: id)
    }

    func tableView(_ tableView: UITableView, estimatedHeightForRowAt indexPath: IndexPath) -> CGFloat {
        self.tableView(tableView, heightForRowAt: indexPath)
    }

    func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        guard sections.indices.contains(section), !sections[section].title.isEmpty else { return 0 }
        return 30
    }

    func tableView(_ tableView: UITableView, estimatedHeightForHeaderInSection section: Int) -> CGFloat {
        self.tableView(tableView, heightForHeaderInSection: section)
    }

    func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        guard sections.indices.contains(section), !sections[section].title.isEmpty else { return nil }
        guard let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: GitHubSectionHeaderView.reuseID) as? GitHubSectionHeaderView else { return nil }
        let sec = sections[section]
        header.show(title: sec.title, shown: sec.shown, total: sec.total)
        return header
    }

    func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool {
        dataSource?.itemIdentifier(for: indexPath) != Self.warningRow
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard let id = dataSource?.itemIdentifier(for: indexPath), let row = rowsByID[id] else { return }
        actions.openIssue(IssueRoute(row.issue))
    }

    func tableView(
        _ tableView: UITableView,
        trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath
    ) -> UISwipeActionsConfiguration? {
        guard let id = dataSource?.itemIdentifier(for: indexPath), let row = rowsByID[id] else { return nil }
        let worktree = UIContextualAction(style: .normal, title: "Worktree") { [weak self] _, _, done in
            self?.actions.createWorktree(row.issue)
            done(true)
        }
        worktree.image = UIImage(systemName: "arrow.triangle.branch")
        worktree.backgroundColor = .systemBlue
        let config = UISwipeActionsConfiguration(actions: [worktree])
        config.performsFirstActionWithFullSwipe = true
        return config
    }

    func tableView(
        _ tableView: UITableView,
        contextMenuConfigurationForRowAt indexPath: IndexPath,
        point: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let id = dataSource?.itemIdentifier(for: indexPath), let row = rowsByID[id] else { return nil }
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            var items: [UIAction] = [
                UIAction(title: "Create Worktree", image: UIImage(systemName: "arrow.triangle.branch")) { _ in
                    self?.actions.createWorktree(row.issue)
                },
            ]
            for place in row.places {
                items.append(UIAction(
                    title: "Open Workspace on \(place.computer)",
                    image: UIImage(systemName: "laptopcomputer")
                ) { _ in
                    self?.actions.openWorkspace(WorkspaceKey(device: place.device, workspace: place.workspace))
                })
            }
            if let url = row.issue.url {
                items.append(UIAction(title: "Open on GitHub", image: UIImage(systemName: "safari")) { _ in
                    self?.actions.openURL(url)
                })
                items.append(UIAction(title: "Share", image: UIImage(systemName: "square.and.arrow.up")) { _ in
                    self?.presentShare(url, from: indexPath)
                })
            }
            return UIMenu(children: items)
        }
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
            if ip.row == 0 {
                top = table.rectForHeader(inSection: ip.section).minY - 8
            } else {
                top = table.rectForRow(at: ip).minY
            }
        } else {
            return
        }
        let inset = table.adjustedContentInset
        let lowest = -inset.top
        let highest = max(lowest, table.contentSize.height + inset.bottom - table.bounds.height)
        table.setContentOffset(CGPoint(x: table.contentOffset.x, y: min(max(top - inset.top, lowest), highest)), animated: false)
    }

    @objc private func pulledRefresh(_ control: UIRefreshControl) {
        Task { @MainActor in
            await actions.refresh()
            control.endRefreshing()
        }
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        follower.scrolled()
    }
}
