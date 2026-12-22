import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import UIKit

/// The Labs renderer showing a terminal followed live (`TermLiveSession`),
/// its cells fit to the room at the size the last paint set.
struct TermLiveSurface: UIViewRepresentable {
    let session: TermLiveSession
    let look: TermLook
    /// While a pinch resizes the terminal, how much larger to show it.
    var scale: CGFloat?
    /// The zoom of a terminal that keeps its own size.
    var zoom: CGFloat
    /// Whether a pinch resizes the terminal rather than zooming in.
    var resizes: Bool
    /// Whether a double tap has a size to go back from.
    var resets: Bool
    /// A tap with nothing selected: the keyboard comes or goes.
    var onTap: () -> Void
    var onReset: () -> Void
    var onPaste: (String) -> Void
    /// How far apart the fingers are now over at first, and whether they
    /// just lifted.
    var onPinch: (CGFloat, Bool) -> Void
    /// Wheel notches, above zero going back, on the alternate screen or
    /// with mouse reports on.
    var onWheel: (Int) -> Void

    func makeUIView(context: Context) -> TermLiveView {
        TermLiveView(emulator: session.emulator, name: TermRecorder.name(session.key), scale: context.environment.displayScale, look: look)
    }

    func updateUIView(_ view: TermLiveView, context: Context) {
        view.grid = session.grid
        view.look = look
        view.pinchScale = scale
        view.zoom = zoom
        view.resizes = resizes
        // Under the waiting view its rows are the past: not read out.
        view.accessibilityElementsHidden = session.phase != .live
        view.onTap = onTap
        view.onDoubleTap = resets ? onReset : nil
        view.onPaste = onPaste
        view.onPinch = onPinch
        view.onWheel = onWheel
    }
}

/// Holds the scroll host, made again when the font that fits the grid in
/// the room changes: on a paint for another size, a new room, another font,
/// or a zoom. Zoomed in, the enlarged screen moves under the finger instead
/// of scrolling its history, as in the current view.
@MainActor
final class TermLiveView: UIView {
    private let emulator: TermEmulator
    /// Tells this terminal from others while recording measurements.
    private let name: String
    private let scale: CGFloat
    private let panner = UIScrollView()
    private(set) var host: TermScrollHost?
    private var fontSize: CGFloat = 0
    /// A pinch that only zooms, while the fingers are down.
    private var fingers: CGFloat = 1
    var grid = TermSize(cols: 80, rows: 24) {
        didSet { if grid != oldValue { setNeedsLayout() } }
    }
    var look: TermLook {
        didSet {
            guard look != oldValue else { return }
            if look.font != oldValue.font {
                fontSize = 0
                setNeedsLayout()
            }
            backgroundColor = UIColor(look.paper)
            host?.setTheme(look.theme)
        }
    }
    var pinchScale: CGFloat? {
        didSet { if pinchScale != oldValue { setNeedsLayout() } }
    }
    var zoom: CGFloat = 1 {
        didSet { if zoom != oldValue { setNeedsLayout() } }
    }
    var resizes = false
    var onTap: () -> Void = {}
    var onDoubleTap: (() -> Void)? {
        didSet { host?.onDoubleTap = onDoubleTap }
    }
    var onPaste: (String) -> Void = { _ in }
    var onPinch: (CGFloat, Bool) -> Void = { _, _ in }
    var onWheel: (Int) -> Void = { _ in }

    init(emulator: TermEmulator, name: String, scale: CGFloat, look: TermLook = TermLook()) {
        self.emulator = emulator
        self.name = name
        self.scale = scale
        self.look = look
        super.init(frame: .zero)
        backgroundColor = UIColor(look.paper)
        clipsToBounds = true
        panner.backgroundColor = .clear
        panner.contentInsetAdjustmentBehavior = .never
        panner.isScrollEnabled = false
        panner.panGestureRecognizer.maximumNumberOfTouches = 1
        addSubview(panner)
        addGestureRecognizer(UIPinchGestureRecognizer(target: self, action: #selector(pinched(_:))))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    @objc private func pinched(_ recognizer: UIPinchGestureRecognizer) {
        switch recognizer.state {
        case .began, .changed:
            if resizes { return onPinch(recognizer.scale, false) }
            fingers = recognizer.scale
            setNeedsLayout()
        case .ended, .cancelled, .failed:
            fingers = 1
            setNeedsLayout()
            onPinch(recognizer.scale, true)
        default:
            break
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.width > 0, bounds.height > 0 else { return }
        let inset = TermPaneSource.inset
        let fitted = TermCellMetrics.fontSize(fitting: grid.cols, in: bounds.width - inset.width,
                                              rows: grid.rows, height: bounds.height - inset.height, font: look.font)
        let size = min(TermLook.largest, fitted * max(1, zoom))
        if host == nil || abs(size - fontSize) > 0.01 {
            host?.removeFromSuperview()
            let made = TermScrollHost(emulator: emulator, fontSize: size, scale: scale, look: look)
            made.terminal.measured = (.bytes, name)
            made.onTap = { [weak self] in self?.onTap() }
            made.onDoubleTap = onDoubleTap
            made.onPaste = { [weak self] in self?.onPaste($0) }
            made.onWheel = { [weak self] in self?.onWheel($0) }
            panner.addSubview(made)
            host = made
            fontSize = size
        }
        guard let host else { return }
        var room = bounds.size
        let zoomed = size > fitted + 0.01
        if zoomed {
            room.width = max(room.width, CGFloat(grid.cols) * host.cell.width + inset.width)
            room.height = max(room.height, CGFloat(grid.rows) * host.cell.height + inset.height)
        }
        panner.frame = bounds
        panner.isScrollEnabled = zoomed
        host.scrolls = !zoomed
        // Enlarged from the top left, where the text starts.
        let scale = pinchScale ?? fingers
        host.transform = .identity
        host.frame = CGRect(origin: .zero, size: room)
        host.transform = CGAffineTransform(translationX: room.width * (scale - 1) / 2, y: room.height * (scale - 1) / 2).scaledBy(x: scale, y: scale)
        if panner.contentSize != room {
            panner.contentSize = room
            // On the newest rows, as the terminal shows them.
            panner.contentOffset = CGPoint(x: 0, y: max(0, room.height - bounds.height))
        }
    }
}
