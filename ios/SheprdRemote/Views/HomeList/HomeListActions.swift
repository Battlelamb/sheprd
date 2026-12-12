import SheprdRemoteCore
import UIKit

/// What a Home row offers beyond a tap: Read or Unread, the star, and
/// Summarize at its leading edge, Close at its trailing edge, and the same
/// in its long-press menu, as the SwiftUI lists offer them
/// (`summarizeSwipe`, `favoriteSwipe`, `closeSwipe`).
extension HomeListController {
    func tableView(
        _ tableView: UITableView, leadingSwipeActionsConfigurationForRowAt indexPath: IndexPath
    ) -> UISwipeActionsConfiguration? {
        guard let content = content(at: indexPath) else { return nil }
        let model = model
        var actions: [UIContextualAction] = []
        if let read = content.read {
            actions.append(Self.action(
                read.unread ? String(localized: "Read") : String(localized: "Unread"),
                symbol: read.unread ? "envelope.open.fill" : "envelope.badge.fill",
                color: read.unread ? .systemGray : .systemBlue
            ) { model.setRead(read.unread, [read.key]) })
        }
        if let favorite = content.favorite {
            actions.append(Self.action(
                favorite.favorite ? String(localized: "Unfavorite") : String(localized: "Favorite"),
                symbol: favorite.favorite ? "star.slash.fill" : "star.fill",
                color: .systemYellow
            ) { model.toggleFavorite(favorite) })
        }
        if let key = content.summarize {
            actions.append(Self.action(String(localized: "Summarize"), symbol: "sparkles", color: .systemIndigo) {
                model.summarize(key)
            })
        }
        return actions.isEmpty ? nil : UISwipeActionsConfiguration(actions: actions)
    }

    func tableView(
        _ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath
    ) -> UISwipeActionsConfiguration? {
        guard let target = content(at: indexPath)?.close else { return nil }
        let close = self.actions.close
        // It only asks: the list closes once the person confirms.
        return UISwipeActionsConfiguration(actions: [
            Self.action(String(localized: "Close"), symbol: "xmark", color: .systemRed) { close(target) },
        ])
    }

    func tableView(
        _ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let content = content(at: indexPath) else { return nil }
        let model = model
        let close = actions.close
        let select = actions.selectChat
        return UIContextMenuConfiguration(identifier: content.id as NSString, previewProvider: nil) { [weak self] _ in
            var items: [UIMenuElement] = []
            if let select, let key = content.summarize {
                items.append(UIAction(title: String(localized: "Select"), image: UIImage(systemName: "checkmark.circle")) { _ in select(key) })
            }
            if let read = content.read {
                items.append(read.unread
                    ? UIAction(title: String(localized: "Mark as Read"), image: UIImage(systemName: "envelope.open")) { _ in
                        model.setRead(true, [read.key])
                    }
                    : UIAction(title: String(localized: "Mark as Unread"), image: UIImage(systemName: "envelope.badge")) { _ in
                        model.setRead(false, [read.key])
                    })
                items.append(UIAction(title: String(localized: "Manage labels"), image: UIImage(systemName: "tag")) { [weak self] _ in
                    self?.manageLabels(read.key, model: model)
                })
            }
            if let favorite = content.favorite {
                items.append(UIAction(
                    title: favorite.favorite ? String(localized: "Remove from Favorites") : String(localized: "Add to Favorites"),
                    image: UIImage(systemName: favorite.favorite ? "star.slash" : "star")
                ) { _ in model.toggleFavorite(favorite) })
            }
            // Chats offer Close here too; terminal tabs only by swiping.
            if content.summarize != nil, let target = content.close {
                items.append(UIAction(
                    title: String(localized: "Close Chat"), image: UIImage(systemName: "xmark.circle"), attributes: .destructive
                ) { _ in close(target) })
            }
            return UIMenu(children: items)
        }
    }

    private static func action(_ title: String, symbol: String, color: UIColor, run: @escaping @MainActor () -> Void) -> UIContextualAction {
        let action = UIContextualAction(style: .normal, title: title) { _, _, done in
            run()
            done(true)
        }
        action.image = UIImage(systemName: symbol)
        action.backgroundColor = color
        return action
    }
}

extension AppModel {
    /// Starts `key`'s agent again from the row `id` of `table`, whose button
    /// the tap turned off; a refusal, which is told, turns it on again.
    func restart(_ key: PaneKey, row id: String, in table: UITableView) async {
        guard await !restart(key) else { return }
        for case let cell as HomeRowCell in table.visibleCells where cell.content?.id == id { cell.showAction() }
    }
}

extension AppModel {
    /// Asks `key`'s computer to summarize the chat; the summary reaches the
    /// row with the computer's next home, so only a refusal is told.
    func summarize(_ key: PaneKey) {
        Task {
            do {
                try await fleet.summarize(key)
            } catch {
                noticeTitle = String(localized: "No summary")
                notice = error.localizedDescription
            }
        }
    }
}
