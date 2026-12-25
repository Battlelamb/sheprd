import SwiftUI
import UIKit

/// One entry of a `StableMenu`: an action, a titled group of them, or a
/// submenu. Entries are values, compared to tell when the menu changed;
/// their actions are not part of that.
indirect enum MenuEntry: Equatable {
    case action(MenuAction)
    case section(String?, [MenuEntry])
    case submenu(String, systemImage: String?, [MenuEntry])

    static func == (a: Self, b: Self) -> Bool {
        switch (a, b) {
        case let (.action(a), .action(b)): a == b
        case let (.section(at, ae), .section(bt, be)): at == bt && ae == be
        case let (.submenu(at, ai, ae), .submenu(bt, bi, be)): at == bt && ai == bi && ae == be
        default: false
        }
    }
}

/// A menu entry that does something when chosen. `isOn` ticks it;
/// `keepsMenuOpen` leaves the menu open after it, for choices made several
/// at a time.
struct MenuAction: Equatable {
    var title: String
    var accessibilityLabel: String?
    var systemImage: String?
    var isOn = false
    var isDisabled = false
    var keepsMenuOpen = false
    var perform: () -> Void

    static func == (a: Self, b: Self) -> Bool {
        a.title == b.title && a.accessibilityLabel == b.accessibilityLabel && a.systemImage == b.systemImage && a.isOn == b.isOn
            && a.isDisabled == b.isDisabled && a.keepsMenuOpen == b.keepsMenuOpen
    }
}

extension MenuEntry {
    /// `isOn` ticks it, as a picker ticks its choice.
    static func button(_ title: String, systemImage: String? = nil, isOn: Bool = false, isDisabled: Bool = false,
                       perform: @escaping () -> Void) -> Self {
        .action(MenuAction(title: title, systemImage: systemImage, isOn: isOn, isDisabled: isDisabled, perform: perform))
    }

    static func toggle(_ title: String, systemImage: String? = nil, accessibilityLabel: String? = nil, isOn: Bool, isDisabled: Bool = false,
                       keepsMenuOpen: Bool = false, set: @escaping (Bool) -> Void) -> Self {
        .action(MenuAction(title: title, accessibilityLabel: accessibilityLabel, systemImage: systemImage,
                           isOn: isOn, isDisabled: isDisabled, keepsMenuOpen: keepsMenuOpen) { set(!isOn) })
    }
}

/// How a `StableMenu`'s button looks.
enum StableMenuLook: Equatable {
    /// A symbol, as a navigation bar item: the bar draws the glass.
    case toolbar
    /// A bold symbol in a glass circle of `diameter` points.
    case glassCircle(diameter: CGFloat)
    /// A plain symbol in a square of `side` points, inside a field that
    /// draws the glass around it.
    case inline(side: CGFloat)
}

/// A button that opens a UIKit menu of `entries`, replaced only when the
/// entries change. An open SwiftUI `Menu` is rebuilt whenever the views
/// around it update, even when its own body does not run (`.equatable()`
/// does not help), and iOS cross-fades the rebuilt one in at its top: a
/// menu long enough to scroll jumps back under the finger each time an
/// agent reports or streams. Measured on iOS 27.2 with `MenuScrollTests`.
struct StableMenu: UIViewRepresentable {
    var systemImage: String
    var accessibilityLabel: String
    var look: StableMenuLook = .toolbar
    var isDisabled = false
    var entries: [MenuEntry]

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UIButton {
        let button = UIButton(configuration: Self.configuration(look))
        button.showsMenuAsPrimaryAction = true
        button.setContentHuggingPriority(.required, for: .horizontal)
        button.setContentHuggingPriority(.required, for: .vertical)
        return button
    }

    func updateUIView(_ button: UIButton, context: Context) {
        let coordinator = context.coordinator
        // Always the latest actions; the menu calls them through here.
        coordinator.actions = Self.actions(of: entries)
        if coordinator.entries != entries || button.menu == nil {
            coordinator.entries = entries
            button.menu = UIMenu(children: Self.elements(entries, path: "", coordinator: coordinator))
        }
        if coordinator.systemImage != systemImage || coordinator.look != look {
            coordinator.systemImage = systemImage
            coordinator.look = look
            var configuration = Self.configuration(look)
            configuration.image = UIImage(systemName: systemImage)
            button.configuration = configuration
        }
        button.isEnabled = !isDisabled && context.environment.isEnabled
        button.accessibilityLabel = accessibilityLabel
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UIButton, context: Context) -> CGSize? {
        switch look {
        case let .glassCircle(diameter): CGSize(width: diameter, height: diameter)
        case let .inline(side): CGSize(width: side, height: side)
        case .toolbar: uiView.intrinsicContentSize
        }
    }

    private static func configuration(_ look: StableMenuLook) -> UIButton.Configuration {
        switch look {
        case .toolbar:
            var configuration = UIButton.Configuration.plain()
            configuration.baseForegroundColor = .label
            configuration.contentInsets = .zero
            configuration.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(textStyle: .body, scale: .large)
            return configuration
        case .inline:
            var configuration = UIButton.Configuration.plain()
            configuration.baseForegroundColor = .label
            configuration.contentInsets = .zero
            configuration.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(textStyle: .title3)
            return configuration
        case .glassCircle:
            var configuration = UIButton.Configuration.glass()
            configuration.cornerStyle = .capsule
            configuration.contentInsets = .zero
            configuration.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(textStyle: .body)
                .applying(UIImage.SymbolConfiguration(weight: .bold))
            return configuration
        }
    }

    /// Each action's work by its place in the menu, such as `1.0.2`.
    private static func actions(of entries: [MenuEntry], path: String = "") -> [String: () -> Void] {
        var actions: [String: () -> Void] = [:]
        for (index, entry) in entries.enumerated() {
            let id = path + String(index)
            switch entry {
            case let .action(action): actions[id] = action.perform
            case let .section(_, children), let .submenu(_, _, children):
                actions.merge(Self.actions(of: children, path: id + ".")) { $1 }
            }
        }
        return actions
    }

    private static func elements(_ entries: [MenuEntry], path: String, coordinator: Coordinator) -> [UIMenuElement] {
        entries.enumerated().map { index, entry in
            let id = path + String(index)
            switch entry {
            case let .action(action):
                var attributes: UIMenuElement.Attributes = []
                if action.isDisabled { attributes.insert(.disabled) }
                if action.keepsMenuOpen { attributes.insert(.keepsMenuPresented) }
                let element = UIAction(
                    title: action.title,
                    image: action.systemImage.flatMap { UIImage(systemName: $0) },
                    identifier: UIAction.Identifier(id),
                    attributes: attributes,
                    state: action.isOn ? .on : .off
                ) { [weak coordinator] _ in coordinator?.actions[id]?() }
                if let label = action.accessibilityLabel { element.accessibilityLabel = label }
                return element
            case let .section(title, children):
                return UIMenu(title: title ?? "", options: .displayInline,
                              children: elements(children, path: id + ".", coordinator: coordinator))
            case let .submenu(title, systemImage, children):
                return UIMenu(title: title, image: systemImage.flatMap { UIImage(systemName: $0) },
                              children: elements(children, path: id + ".", coordinator: coordinator))
            }
        }
    }

    @MainActor
    final class Coordinator {
        var entries: [MenuEntry] = []
        var actions: [String: () -> Void] = [:]
        var systemImage: String?
        var look: StableMenuLook?
    }
}
