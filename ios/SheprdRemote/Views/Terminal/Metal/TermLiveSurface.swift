import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import UIKit

/// The Labs renderer showing a terminal followed live (`TermLiveSession`),
/// its cells fit to the room at the size the last paint set.
struct TermLiveSurface: UIViewRepresentable {
    let session: TermLiveSession
    /// A tap with nothing selected: the keyboard comes or goes.
    var onTap: () -> Void
    var onPaste: (String) -> Void
    /// Wheel notches, above zero going back, on the alternate screen or
    /// with mouse reports on.
    var onWheel: (Int) -> Void

    func makeUIView(context: Context) -> TermLiveView {
        TermLiveView(emulator: session.emulator, name: TermRecorder.name(session.key), scale: context.environment.displayScale)
    }

    func updateUIView(_ view: TermLiveView, context: Context) {
        view.grid = session.grid
        // Under the waiting view its rows are the past: not read out.
        view.accessibilityElementsHidden = session.phase != .live
        view.onTap = onTap
        view.onPaste = onPaste
        view.onWheel = onWheel
    }
}

/// Holds the scroll host, made again when the font that fits the grid in
/// the room changes: on a paint for another size, or a new room.
@MainActor
final class TermLiveView: UIView {
    private let emulator: TermEmulator
    /// Tells this terminal from others while recording measurements.
    private let name: String
    private let scale: CGFloat
    private var host: TermScrollHost?
    private var fontSize: CGFloat = 0
    var grid = TermSize(cols: 80, rows: 24) {
        didSet { if grid != oldValue { setNeedsLayout() } }
    }
    var onTap: () -> Void = {}
    var onPaste: (String) -> Void = { _ in }
    var onWheel: (Int) -> Void = { _ in }

    init(emulator: TermEmulator, name: String, scale: CGFloat) {
        self.emulator = emulator
        self.name = name
        self.scale = scale
        super.init(frame: .zero)
        backgroundColor = .black
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.width > 0, bounds.height > 0 else { return }
        let inset = TermPaneSource.inset
        let size = TermCellMetrics.fontSize(fitting: grid.cols, in: bounds.width - inset.width,
                                            rows: grid.rows, height: bounds.height - inset.height)
        if host == nil || abs(size - fontSize) > 0.01 {
            host?.removeFromSuperview()
            let made = TermScrollHost(emulator: emulator, fontSize: size, scale: scale)
            made.terminal.measured = (.bytes, name)
            made.onTap = { [weak self] in self?.onTap() }
            made.onPaste = { [weak self] in self?.onPaste($0) }
            made.onWheel = { [weak self] in self?.onWheel($0) }
            addSubview(made)
            host = made
            fontSize = size
        }
        host?.frame = bounds
    }
}
