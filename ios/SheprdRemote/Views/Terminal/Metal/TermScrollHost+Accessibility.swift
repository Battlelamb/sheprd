import SheprdTerminal
import UIKit

/// VoiceOver on the Metal terminal, which draws no text it could find: each
/// visible row is an element of its own, read from the emulator's cells as
/// they are when asked, so output costs nothing here. Hidden text (SGR 8)
/// is never read (`TermGridRow.spoken`).
extension TermScrollHost {
    override var isAccessibilityElement: Bool {
        get { false }
        set {}
    }

    /// The rows, and nothing else: the scroll view and its overlays under
    /// them have nothing to read.
    override var accessibilityElements: [Any]? {
        get {
            matchSpokenRows()
            return spokenRows
        }
        set {}
    }

    /// Tells VoiceOver when there are more or fewer rows; a row that only
    /// changed keeps its element, and so VoiceOver's place.
    func followSpokenRows() {
        guard UIAccessibility.isVoiceOverRunning, matchSpokenRows() else { return }
        UIAccessibility.post(notification: .layoutChanged, argument: nil)
    }

    @discardableResult
    private func matchSpokenRows() -> Bool {
        let count = terminal.rows.count
        guard spokenRows.count != count else { return false }
        if spokenRows.count > count {
            spokenRows.removeLast(spokenRows.count - count)
        } else {
            for index in spokenRows.count..<count { spokenRows.append(TermRowElement(index, in: self)) }
        }
        return true
    }

    func spoken(_ index: Int) -> String? {
        terminal.rows.indices.contains(index) ? terminal.rows[index].spoken : nil
    }

    /// The part of row `index` that shows, in this view.
    func frame(ofRow index: Int) -> CGRect {
        CGRect(x: 0, y: CGFloat(index) * cell.height - terminal.scrolled, width: bounds.width, height: cell.height)
            .intersection(bounds)
    }

    /// A three-finger swipe goes where one finger's does: through the
    /// phone's history, or to a program that reads the wheel.
    override func accessibilityScroll(_ direction: UIAccessibilityScrollDirection) -> Bool {
        let back: Bool
        switch direction {
        case .up, .previous: back = true
        case .down, .next: back = false
        default: return false
        }
        let page = max(1, bar.visible - 1)
        if route == .remote {
            notches((back ? 1 : -1) * max(1, page / TermWheelSwipe.notchLines))
            return true
        }
        let last = max(0, scroller.contentSize.height - scroller.bounds.height)
        let y = min(last, max(0, scroller.contentOffset.y + CGFloat(back ? -page : page) * cell.height))
        guard y != scroller.contentOffset.y else { return false }
        scroller.contentOffset.y = y
        let row = Int((y / cell.height).rounded()) + 1
        UIAccessibility.post(notification: .pageScrolled, argument: "Lines \(row) to \(row + bar.visible - 1) of \(bar.total)")
        return true
    }
}

/// One visible row of the terminal, for VoiceOver.
@MainActor
final class TermRowElement: UIAccessibilityElement {
    private let index: Int
    private weak var host: TermScrollHost?

    init(_ index: Int, in host: TermScrollHost) {
        self.index = index
        self.host = host
        super.init(accessibilityContainer: host)
    }

    /// Blank rows, and those only drawing a box, are passed over.
    override var isAccessibilityElement: Bool {
        get { host?.spoken(index) != nil }
        set {}
    }

    override var accessibilityLabel: String? {
        get { host?.spoken(index) }
        set {}
    }

    override var accessibilityTraits: UIAccessibilityTraits {
        get { .staticText }
        set {}
    }

    override var accessibilityFrame: CGRect {
        get { host.map { UIAccessibility.convertToScreenCoordinates($0.frame(ofRow: index), in: $0) } ?? .zero }
        set {}
    }

    /// A double tap does what a tap does: brings the keyboard, or takes it
    /// down.
    override func accessibilityActivate() -> Bool {
        guard let tap = host?.onTap else { return false }
        tap()
        return true
    }

    override func accessibilityScroll(_ direction: UIAccessibilityScrollDirection) -> Bool {
        host?.accessibilityScroll(direction) ?? false
    }
}
