import SheprdTerminal
import UIKit

/// The Labs renderer with scrollback and selection
/// (docs/ios-terminal-ghostty-spike.md, step 6). A transparent scroll view
/// as tall as the whole history sits over the Metal view: UIKit's own
/// scrolling, bounce, and indicator drive which history row the emulator
/// shows and how many pixels past it, so scrolling is pixel smooth.
///
/// Selection goes through libghostty-vt's: a long press selects the word,
/// its drag extends it, the handles and copy menu are the current
/// terminal's (`TermHandles`, `TermMenuView`). The content view's
/// coordinates are the history's, a row per line height, so handles and
/// menu scroll with the text.
@MainActor
final class TermScrollHost: UIView, UIScrollViewDelegate {
    let terminal: TermMetalView
    private let scroller = UIScrollView()
    private let content = UIView()
    private let handles = CAShapeLayer()
    private let grip = TermScrollGrip()
    private let menu = TermMenuView()
    private var bar = TermScrollbar(total: 0, offset: 0, visible: 0)
    /// Whether the view stays on the newest output as it comes.
    private var following = true
    /// Set while this view moves the scroll view itself.
    private var moving = false
    private var pressed: TermScreenSelection?
    private var held: TermHandleDrag?
    private var shows = 0
    /// Text the menu's Paste hands back.
    var onPaste: ((String) -> Void)?
    var onTap: (() -> Void)?
    /// Wheel notches for the computer, above zero going back. Set, a swipe
    /// on the alternate screen or with mouse reports on sends them instead
    /// of scrolling the phone's history (the plan's "Scrolling" rule).
    var onWheel: ((Int) -> Void)? {
        didSet { followRoute() }
    }
    private let wheel = UIPanGestureRecognizer()
    private var swipe = TermWheelSwipe()
    private var coasting: Task<Void, Never>?
    private var route = TermScrollRoute.local

    init(emulator: TermEmulator, fontSize: CGFloat, scale: CGFloat) {
        terminal = TermMetalView(emulator: emulator, fontSize: fontSize, scale: scale)
        super.init(frame: .zero)
        backgroundColor = .black
        clipsToBounds = true
        addSubview(terminal)
        scroller.backgroundColor = .clear
        scroller.indicatorStyle = .white
        scroller.contentInsetAdjustmentBehavior = .never
        scroller.alwaysBounceVertical = true
        scroller.delegate = self
        addSubview(scroller)
        scroller.addSubview(content)
        handles.fillColor = tintColor.cgColor
        content.layer.addSublayer(handles)
        menu.isUserInteractionEnabled = false
        content.addSubview(menu)
        grip.changed = { [weak self] state, point in self?.drag(state, at: point) }
        content.addSubview(grip)
        let press = UILongPressGestureRecognizer(target: self, action: #selector(pressed(_:)))
        press.minimumPressDuration = 0.4
        scroller.addGestureRecognizer(press)
        scroller.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tapped(_:))))
        wheel.addTarget(self, action: #selector(wheeled(_:)))
        wheel.maximumNumberOfTouches = 1
        wheel.isEnabled = false
        scroller.addGestureRecognizer(wheel)
        terminal.onScrollbar = { [weak self] in self?.update($0) }
        terminal.onFrame = { [weak self] in
            self?.followSelection()
            self?.followRoute()
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    private var cell: CGSize { terminal.metrics.cellSize }
    private var emulator: TermEmulator { terminal.emulator }

    override func layoutSubviews() {
        super.layoutSubviews()
        terminal.frame = bounds
        // The scroll view covers exactly the rows, so its offset maps to
        // history rows; any room below them shows the terminal's paper.
        let rows = CGFloat(max(1, bar.visible))
        scroller.frame = CGRect(x: 0, y: 0, width: bounds.width, height: rows * cell.height)
        layoutContent()
    }

    private func layoutContent() {
        let height = CGFloat(max(bar.total, bar.visible)) * cell.height
        moving = true
        scroller.contentSize = CGSize(width: bounds.width, height: height)
        content.frame = CGRect(x: 0, y: 0, width: bounds.width, height: height)
        menu.frame = content.bounds
        grip.frame = content.bounds
        if following { scroller.contentOffset.y = max(0, height - scroller.bounds.height) }
        moving = false
    }

    private func update(_ scrollbar: TermScrollbar) {
        let resized = scrollbar.visible != bar.visible
        bar = scrollbar
        if resized { setNeedsLayout() }
        // Leave a finger or a coast alone; the content grows under it.
        if scroller.isTracking || scroller.isDecelerating {
            moving = true
            scroller.contentSize.height = CGFloat(max(bar.total, bar.visible)) * cell.height
            content.frame.size.height = scroller.contentSize.height
            moving = false
        } else {
            layoutContent()
        }
    }

    // MARK: Scrolling

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        guard !moving else { return }
        let bottom = max(0, scrollView.contentSize.height - scrollView.bounds.height)
        let y = scrollView.contentOffset.y
        following = y >= bottom - 0.5
        if following {
            terminal.scroll(to: nil)
            return
        }
        let row = Int((max(0, y) / cell.height).rounded(.down))
        let pixel = (y - CGFloat(row) * cell.height) * terminal.contentScaleFactor
        terminal.scroll(to: (row, pixel))
    }

    func scrollViewDidScrollToTop(_ scrollView: UIScrollView) {
        scrollViewDidScroll(scrollView)
    }

    /// One gesture goes to one place: the phone's history on the primary
    /// screen, wheel notches when the program takes the mouse or the
    /// alternate screen, where the view stays on the newest rows.
    private func followRoute() {
        let wanted: TermScrollRoute = onWheel == nil ? .local : emulator.scrollRoute
        guard wanted != route else { return }
        route = wanted
        scroller.isScrollEnabled = wanted == .local
        wheel.isEnabled = wanted == .remote
        if wanted == .remote {
            coasting?.cancel()
            following = true
            terminal.scroll(to: nil)
            layoutContent()
        }
    }

    @objc private func wheeled(_ recognizer: UIPanGestureRecognizer) {
        let line = cell.height
        let moved = recognizer.translation(in: self).y
        switch recognizer.state {
        case .began:
            coasting?.cancel()
            _ = swipe.moved(to: 0, line: line)
        case .changed:
            notches(swipe.moved(to: moved, line: line))
        case .ended:
            // About where a scroll view's normal deceleration would stop.
            let predicted = moved + recognizer.velocity(in: self).y * 0.5
            coast(swipe.ended(at: moved, predicted: predicted, line: line))
        default:
            _ = swipe.ended(at: moved, predicted: moved, line: line)
        }
    }

    private func notches(_ count: Int) {
        for _ in 0..<abs(count) { onWheel?(count.signum()) }
    }

    /// Sends `count` notches one by one, quickly then slowing, like momentum.
    private func coast(_ count: Int) {
        guard count != 0 else { return }
        coasting = Task { @MainActor [weak self] in
            for step in 0..<abs(count) {
                guard !Task.isCancelled, let self, route == .remote else { return }
                notches(count.signum())
                try? await Task.sleep(for: .milliseconds(25 + step * 6))
            }
        }
    }

    #if DEBUG
    /// The simulator loop's checks without touches, a second after the
    /// output settles: `-rendererDemoScroll 12.5` scrolls to history row
    /// 12 and half the next, `-rendererDemoSelect ROW,COLUMN` selects the
    /// word there, in screen rows, and shows the copy menu.
    /// `-rendererDemoSweep YES`: scrolls up a quarter line each display
    /// refresh for 600 refreshes, as a steady finger would, to time
    /// scrolling frames.
    private func sweepUp() {
        var left = 600
        let step = cell.height / 4
        let link = CADisplayLink(target: TermSweep { [weak self] link in
            guard let self, left > 0 else {
                link.invalidate()
                return
            }
            left -= 1
            scroller.contentOffset.y = max(0, scroller.contentOffset.y - step)
        }, selector: #selector(TermSweep.tick(_:)))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
    }

    func debugLaunch() {
        let defaults = UserDefaults.standard
        let scroll = defaults.object(forKey: "rendererDemoScroll") == nil ? nil : defaults.double(forKey: "rendererDemoScroll")
        let target = defaults.string(forKey: "rendererDemoSelect")?.split(separator: ",").compactMap { Int($0) }
        let sweep = defaults.bool(forKey: "rendererDemoSweep")
        guard scroll != nil || target != nil || sweep else { return }
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(4))
            guard let self else { return }
            if sweep { sweepUp() }
            if let scroll {
                scroller.setContentOffset(CGPoint(x: 0, y: scroll * cell.height), animated: false)
            }
            if let target, target.count == 2 {
                let at = TermScreenPoint(row: target[0], column: target[1])
                select(emulator.word(at: at) ?? TermScreenSelection(start: at, end: at))
                showMenu()
            }
        }
    }
    #endif

    // MARK: Selection

    private func point(_ location: CGPoint) -> TermScreenPoint {
        TermScreenPoint(row: max(0, Int(location.y / cell.height)),
                        column: max(0, min(max(0, emulator.columns - 1), Int(location.x / cell.width))))
    }

    private var selection: TermSelection? {
        emulator.selection.map {
            TermSelection(anchor: .init(row: $0.start.row, column: $0.start.column),
                          head: .init(row: $0.end.row, column: $0.end.column))
        }
    }

    private func select(_ chosen: TermScreenSelection?) {
        emulator.select(chosen)
        terminal.refresh()
        drawHandles()
    }

    @objc private func pressed(_ recognizer: UILongPressGestureRecognizer) {
        let at = point(recognizer.location(in: content))
        switch recognizer.state {
        case .began:
            let word = emulator.word(at: at) ?? TermScreenSelection(start: at, end: at)
            pressed = word
            menu.dismiss()
            select(word)
        case .changed:
            guard let pressed else { return }
            select(at < pressed.start ? TermScreenSelection(start: at, end: pressed.end)
                : TermScreenSelection(start: pressed.start, end: max(at, pressed.end)))
        case .ended:
            showMenu()
        default:
            break
        }
    }

    @objc private func tapped(_ recognizer: UITapGestureRecognizer) {
        guard let current = emulator.selection else {
            onTap?()
            return
        }
        let at = point(recognizer.location(in: content))
        if current.start <= at, at <= current.end {
            showMenu(at: recognizer.location(in: content))
        } else {
            menu.dismiss()
            select(nil)
        }
    }

    /// A handle follows the finger cell by cell; the other end stays.
    private func drag(_ state: UIGestureRecognizer.State, at location: CGPoint) {
        switch state {
        case .began:
            held = selection.flatMap { TermHandleDrag(TermHandles($0, cell: cell), at: location) }
            menu.dismiss()
        case .changed:
            guard let held else { return }
            let moved = point(CGPoint(x: location.x - held.offset.width, y: location.y - held.offset.height))
            let fixed = TermScreenPoint(row: held.fixed.row, column: held.fixed.column)
            select(TermScreenSelection(start: fixed, end: moved))
        case .ended, .cancelled:
            held = nil
            showMenu()
        default:
            break
        }
    }

    private func showMenu(at location: CGPoint? = nil) {
        guard let selection else { return }
        let handles = TermHandles(selection, cell: cell)
        menu.clear = handles.bounds
        menu.copy = { [weak self] in
            guard let self else { return }
            if let text = emulator.text() { UIPasteboard.general.string = text }
            select(nil)
        }
        menu.selectAll = { [weak self] in
            guard let self else { return }
            select(emulator.everything())
            showMenu()
        }
        menu.paste = { [weak self] in
            if let text = UIPasteboard.general.string { self?.onPaste?(text) }
            self?.select(nil)
        }
        shows += 1
        menu.shown = shows
        menu.present(at: location ?? handles.menu)
    }

    /// Output moves the terminal's tracked selection; the handles follow.
    private func followSelection() {
        guard !handles.isHidden || emulator.selection != nil else { return }
        drawHandles()
    }

    private func drawHandles() {
        guard let selection else {
            handles.path = nil
            handles.isHidden = true
            grip.handles = nil
            return
        }
        let geometry = TermHandles(selection, cell: cell)
        let path = CGMutablePath()
        for end in [TermSelection.End.start, .end] {
            path.addRect(geometry.bar(end).insetBy(dx: -1, dy: 0))
            path.addEllipse(in: geometry.knob(end))
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        handles.path = path
        handles.isHidden = false
        CATransaction.commit()
        grip.handles = geometry
    }
}

#if DEBUG
@MainActor
private final class TermSweep: NSObject {
    let step: (CADisplayLink) -> Void
    init(_ step: @escaping (CADisplayLink) -> Void) { self.step = step }
    @objc func tick(_ link: CADisplayLink) { step(link) }
}
#endif

/// Takes touches only on a handle's target, so elsewhere the scroll view
/// scrolls and the long press selects.
@MainActor
private final class TermScrollGrip: UIView {
    var handles: TermHandles?
    var changed: (UIGestureRecognizer.State, CGPoint) -> Void = { _, _ in }

    override init(frame: CGRect) {
        super.init(frame: frame)
        let recognizer = UILongPressGestureRecognizer(target: self, action: #selector(pressed(_:)))
        recognizer.minimumPressDuration = 0
        addGestureRecognizer(recognizer)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        handles?.end(at: point) != nil
    }

    @objc private func pressed(_ recognizer: UILongPressGestureRecognizer) {
        changed(recognizer.state, recognizer.location(in: self))
    }
}
