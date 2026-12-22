import Metal
import QuartzCore
import SheprdTerminal
import UIKit

/// The Labs terminal renderer (docs/ios-terminal-ghostty-spike.md, step 3):
/// a `CAMetalLayer` a display link redraws up to 120 times a second, only
/// while the emulator has something new or the view scrolls. Between
/// bursts the link pauses, so an idle terminal costs no frames.
///
/// It draws the emulator's viewport from `row`, moved up `pixel` pixels,
/// with the next row partly showing below: `TermScrollHost` sets those from
/// its scroll view for pixel-smooth scrollback.
@MainActor
final class TermMetalView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }

    let emulator: TermEmulator
    let renderer: TermRenderer?
    var metrics: TermCellMetrics { renderer?.metrics ?? fallbackMetrics }
    /// The latest history size, for the scroll view.
    var onScrollbar: ((TermScrollbar) -> Void)?
    /// Frame timing every half second while drawing.
    var onStats: ((TermFrameStats.Summary) -> Void)?
    /// After each new frame from the emulator, so overlays can follow it.
    var onFrame: (() -> Void)?

    /// Which run the recorder counts this view's frames in, and the terminal
    /// whose keys it times, if any.
    var measured: (path: TermMeasurements.Path, pane: String?) = (.demo, nil)
    /// The cursor's blink and its timer (`TermMetalView+Blink`).
    var blink = TermCursorBlink()
    var blinkTimer: Timer?
    /// The viewport's rows as last read, for VoiceOver.
    var rows: [TermGridRow] { scene.rows }
    var theme: TermTheme {
        get { scene.theme }
        set {
            scene.theme = newValue
            needsBuild = true
            wake()
        }
    }
    /// How far the rows are moved up, in points.
    var scrolled: CGFloat { shown.pixel / max(1, contentScaleFactor) }

    private let fallbackMetrics: TermCellMetrics
    private var scene = TermScene()
    private var scrollbar = TermScrollbar(total: 0, offset: 0, visible: 0)
    private var link: CADisplayLink?
    private var pacer = TermFramePacer()
    private(set) var needsBuild = true
    private var needsDraw = true
    /// Every row next frame, as after the selection changed.
    private var forceFrame = true
    /// Where the scroll view wants the viewport: its first history row and
    /// how far past it, in pixels. Nil follows the output.
    private var wanted: (row: Int, pixel: CGFloat)?
    private var shown: (row: Int, pixel: CGFloat) = (0, 0)
    /// The key press the screen echoes, while recording, and the rows that
    /// changed with it: timed by the first frame showing all their glyphs.
    private var echo: (pressed: Double, rows: Set<Int>)?
    /// The window scene's state; tests set their own.
    lazy var sceneState: () -> UIScene.ActivationState = { [weak self] in
        self?.window?.windowScene?.activationState ?? .unattached
    }
    /// Times frames as the display shows them, while recording.
    private let presented = TermPresentedFrames()
    private var drewLastTick = false

    init(emulator: TermEmulator, fontSize: CGFloat, scale: CGFloat, font: TermFont = TermFont()) {
        self.emulator = emulator
        let metrics = TermCellMetrics(fontSize: fontSize, scale: scale, font: font)
        fallbackMetrics = metrics
        renderer = TermRenderer(metrics: metrics)
        super.init(frame: .zero)
        isOpaque = true
        contentScaleFactor = scale
        if let layer = layer as? CAMetalLayer {
            layer.device = renderer?.device
            layer.pixelFormat = .bgra8Unorm
            layer.framebufferOnly = true
            layer.contentsScale = scale
        }
        emulator.onChange = { [weak self] in
            Task { @MainActor in self?.wake() }
        }
        renderer?.atlas.onArrival = { [weak self] in
            self?.needsBuild = true
            self?.wake()
        }
        watchBlinkSettings()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        if let layer = layer as? CAMetalLayer {
            layer.drawableSize = CGSize(width: bounds.width * contentScaleFactor, height: bounds.height * contentScaleFactor)
        }
        needsDraw = true
        wake()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil else {
            link?.invalidate()
            link = nil
            blinkAllowedChanged()
            return
        }
        blinkAllowedChanged()
        guard link == nil else { return }
        let link = CADisplayLink(target: TermLinkTarget(self), selector: #selector(TermLinkTarget.tick))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    /// Whether the display link is paused, with nothing to draw.
    var isResting: Bool { link?.isPaused == true }

    /// Asks for frames again, after output or a scroll.
    func wake() {
        pacer.woke()
        if link?.isPaused == true {
            pacer.resumed()
            drewLastTick = false
            link?.isPaused = false
        }
    }

    /// Shows the history from screen row `row`, `pixel` pixels further down;
    /// nil follows the output at the bottom.
    func scroll(to position: (row: Int, pixel: CGFloat)?) {
        wanted = position
        wake()
    }

    /// Reads every row again, as after the selection changed.
    func refresh() {
        forceFrame = true
        wake()
    }

    fileprivate func tick(_ link: CADisplayLink) {
        let start = CACurrentMediaTime()
        let interval = link.targetTimestamp - link.timestamp
        let missed = pacer.tick(at: link.timestamp, interval: interval)
        TermRecorder.shared.refreshed(measured.path, interval: interval, missed: missed)
        applyScroll()
        if let frame = emulator.frame(force: forceFrame || scene.rows.isEmpty) {
            // Rows read again for a selection are nobody's echo.
            if !forceFrame, let pane = measured.pane {
                follow(echoIn: frame, of: pane)
            }
            forceFrame = false
            apply(frame)
        }
        guard needsBuild || needsDraw, let renderer, let layer = layer as? CAMetalLayer else {
            // Half a second without changes and no held output: stop until
            // woken. A hold only ends on a frame read, so keep ticking.
            let idle = pacer.idle(at: start, holding: emulator.isHolding)
            if let summary = idle.summary { onStats?(summary) }
            if idle.pause { link.isPaused = true }
            drewLastTick = false
            return
        }
        if needsBuild { renderer.build(scene) }
        // Work is reading and building the frame plus encoding it, without
        // waits for a drawable.
        let built = CACurrentMediaTime() - start
        let echoed = echoShown(by: renderer)
        guard let encoded = renderer.draw(in: layer, scroll: Float(shown.pixel), shown: presentation(of: echoed)) else {
            drewLastTick = false
            return
        }
        if echoed != nil, let pane = measured.pane {
            _ = TermRecorder.shared.answered(measured.path, in: pane)
            echo = nil
        }
        needsBuild = false
        needsDraw = false
        drewLastTick = true
        TermRecorder.shared.drew(measured.path, work: (built + encoded) * 1000)
        if let summary = pacer.drew(at: start, work: (built + encoded) * 1000) { onStats?(summary) }
    }

    /// What times the frame about to be drawn as it shows; nil unless
    /// recording.
    private func presentation(of pressed: Double?) -> (@Sendable (CFTimeInterval) -> Void)? {
        guard TermRecorder.shared.isRecording else { return nil }
        return presented.frame(path: measured.path, pressed: pressed, follows: drewLastTick)
    }

    /// Notes the rows `frame` changed for a key not timed yet. Later output
    /// leaves them alone, unless it moved every row.
    private func follow(echoIn frame: TermFrame, of pane: String) {
        guard let pressed = TermRecorder.shared.waiting(in: pane) else { return echo = nil }
        if echo?.pressed != pressed || frame.full { echo = (pressed, Set(frame.changed.keys)) }
    }

    /// When the key was pressed whose echo the built frame shows whole; nil
    /// while a glyph of it is missing, or without one.
    private func echoShown(by renderer: TermRenderer) -> Double? {
        guard let echo, let pane = measured.pane, echo.rows.isDisjoint(with: renderer.incomplete),
              TermRecorder.shared.waiting(in: pane) == echo.pressed
        else { return nil }
        return echo.pressed
    }

    /// Shows or hides the cursor in a frame of its own, drawn now: waking
    /// the display link for it would keep the link running between blinks.
    func showCursor(_ shows: Bool) {
        guard scene.cursorShown != shows else { return }
        scene.cursorShown = shows
        // A frame that is due anyway shows it, and so does the first one
        // back on the screen: Metal refuses work from the background.
        guard !needsBuild, !isAway, let renderer, let layer = layer as? CAMetalLayer else {
            needsBuild = true
            return
        }
        renderer.build(scene)
        // Without a free drawable the next frame shows it.
        if renderer.draw(in: layer, scroll: Float(shown.pixel)) == nil {
            needsBuild = true
            wake()
        }
    }

    /// Moves the emulator's viewport to the row the scroll view asks for,
    /// before reading the frame, so rows and offset change in one frame.
    private func applyScroll() {
        let target: (row: Int, pixel: CGFloat)
        if let wanted {
            let top = max(0, scrollbar.total - scrollbar.visible)
            target = (min(max(0, wanted.row), top), wanted.pixel)
        } else {
            target = (max(0, scrollbar.total - scrollbar.visible), 0)
        }
        if target.row != shown.row || (wanted == nil && !scrollbar.atBottom) {
            if wanted == nil { emulator.scrollToBottom() } else { emulator.scroll(toRow: target.row) }
        }
        if target.row != shown.row || target.pixel != shown.pixel {
            let uncovers = target.pixel > 0
            let hadBelow = scene.below != nil
            shown = target
            if uncovers {
                scene.below = emulator.row(atScreenRow: target.row + scrollbar.visible)
                needsBuild = true
            } else if hadBelow {
                scene.below = nil
                needsBuild = true
            }
            needsDraw = true
        }
    }

    private func apply(_ frame: TermFrame) {
        if frame.full || scene.rows.count != frame.rows {
            scene.rows = Array(repeating: TermGridRow(cells: []), count: frame.rows)
        }
        for (index, row) in frame.changed where index < scene.rows.count {
            scene.rows[index] = row
        }
        renderer?.atlas.contentChanged()
        scene.cursor = frame.cursor
        scene.foreground = frame.foreground
        scene.background = frame.background
        if shown.pixel > 0 {
            scene.below = emulator.row(atScreenRow: frame.scrollbar.offset + frame.rows)
        }
        if frame.scrollbar != scrollbar {
            scrollbar = frame.scrollbar
            if wanted == nil { shown.row = frame.scrollbar.offset }
            onScrollbar?(frame.scrollbar)
        }
        needsBuild = true
        step(blink.follow(frame.cursor))
        onFrame?()
    }
}

/// Holds the view weakly: a display link retains its target.
@MainActor
private final class TermLinkTarget: NSObject {
    weak var view: TermMetalView?

    init(_ view: TermMetalView) { self.view = view }

    @objc func tick(_ link: CADisplayLink) {
        guard let view else {
            link.invalidate()
            return
        }
        view.tick(link)
    }
}
