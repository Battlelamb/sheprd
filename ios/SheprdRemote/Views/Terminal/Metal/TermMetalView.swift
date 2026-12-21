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

    private let fallbackMetrics: TermCellMetrics
    private var scene = TermScene()
    private var scrollbar = TermScrollbar(total: 0, offset: 0, visible: 0)
    private var link: CADisplayLink?
    private var stats = TermFrameStats()
    private var summarized = CACurrentMediaTime()
    private var idleTicks = 0
    private var needsBuild = true
    private var needsDraw = true
    /// Every row next frame, as after the selection changed.
    private var forceFrame = true
    /// Where the scroll view wants the viewport: its first history row and
    /// how far past it, in pixels. Nil follows the output.
    private var wanted: (row: Int, pixel: CGFloat)?
    private var shown: (row: Int, pixel: CGFloat) = (0, 0)

    init(emulator: TermEmulator, fontSize: CGFloat, scale: CGFloat) {
        self.emulator = emulator
        let metrics = TermCellMetrics(fontSize: fontSize, scale: scale)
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
            return
        }
        guard link == nil else { return }
        let link = CADisplayLink(target: TermLinkTarget(self), selector: #selector(TermLinkTarget.tick))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    /// Asks for frames again, after output or a scroll.
    func wake() {
        idleTicks = 0
        if link?.isPaused == true {
            stats.resumed()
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
        stats.tick(at: link.timestamp, interval: link.targetTimestamp - link.timestamp)
        applyScroll()
        if let frame = emulator.frame(force: forceFrame || scene.rows.isEmpty) {
            forceFrame = false
            apply(frame)
        }
        guard needsBuild || needsDraw, let renderer, let layer = layer as? CAMetalLayer else {
            idleTicks += 1
            // Half a second without changes: stop until woken.
            if idleTicks > 60 { link.isPaused = true }
            return
        }
        if needsBuild { renderer.build(scene) }
        // Work is reading and building the frame plus encoding it, without
        // waits for a drawable.
        let built = CACurrentMediaTime() - start
        guard let encoded = renderer.draw(in: layer, scroll: Float(shown.pixel)) else { return }
        needsBuild = false
        needsDraw = false
        idleTicks = 0
        stats.record(at: start, work: (built + encoded) * 1000)
        if start - summarized >= 0.5 {
            summarized = start
            if let summary = stats.summary(at: start) { onStats?(summary) }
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
