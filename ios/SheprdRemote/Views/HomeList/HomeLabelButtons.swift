import UIKit

/// Each pill keeps the cached image and measured frame from the row layout.
/// Reuse buttons by position and resolve the current name at tap time.
@MainActor
final class HomeLabelButtons {
    var filter: (String) -> Void = { _ in }
    private var names: [String] = []
    private var buttons: [UIButton] = []

    func show(_ labels: [String], in view: UIView, style: HomeRowStyle) {
        names = labels
        while buttons.count < labels.count {
            let button = UIButton(type: .custom)
            let index = buttons.count
            button.addAction(UIAction { [weak self] _ in
                guard let self, names.indices.contains(index) else { return }
                filter(names[index])
            }, for: .touchUpInside)
            view.addSubview(button)
            buttons.append(button)
        }
        for (index, button) in buttons.enumerated() {
            button.isHidden = index >= names.count
            guard !button.isHidden else { continue }
            let name = names[index]
            button.setBackgroundImage(HomeRowLayout.tag(name, style), for: .normal)
            button.accessibilityLabel = String(localized: "Filter by \(name)")
        }
    }

    func place(_ frames: [CGRect]) {
        for (button, frame) in zip(buttons, frames) { button.frame = frame }
    }

    /// A normal row is a single VoiceOver element, unlike a permission card.
    var actions: [UIAccessibilityCustomAction] {
        names.map { name in
            UIAccessibilityCustomAction(name: String(localized: "Filter by \(name)")) { [weak self] _ in
                self?.filter(name)
                return true
            }
        }
    }
}
