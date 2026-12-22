import SheprdRemoteCore
import SheprdTerminal
import SwiftUI

/// A pinch on a terminal held at the phone's size, for both renderers: the
/// text follows the fingers (`TermPinch`), letting go keeps the size, and
/// the terminal is asked for what then fits, as after any change of room.
/// Until its answer comes, what is on screen stays at the new size.
@MainActor
@Observable
final class TermSizing {
    /// What the pill over the terminal says.
    struct Reading: Equatable {
        var size: TermSize
        var points: Int
    }

    private(set) var pinch: TermPinch?
    private(set) var reading: Reading?
    /// The size asked for, until the terminal has it or is not going to.
    private(set) var asked: Int?
    /// The columns on screen, and the text size they were asked for at.
    @ObservationIgnored private var columns = 0
    @ObservationIgnored private var drawn = TermTextSize.standard
    @ObservationIgnored private var hiding: Task<Void, Never>?
    @ObservationIgnored private var waiting: Task<Void, Never>?

    /// How long the pill stays once the fingers lift.
    static let linger: Duration = .milliseconds(1200)
    /// How long the terminal may take before its own size shows again.
    static let patience: Duration = .seconds(2)

    /// How much larger to draw a screen `columns` wide than fits it; nil
    /// when it fits, as once the terminal has taken the size asked for.
    func scale(for columns: Int) -> CGFloat? {
        guard columns == self.columns else { return nil }
        if let pinch { return pinch.live / CGFloat(drawn) }
        return asked.map { CGFloat($0) / CGFloat(drawn) }
    }

    /// The fingers moved over a screen `columns` wide. `fitting` says what
    /// a text size makes of the room.
    func follow(_ magnification: CGFloat, columns: Int, look: TermLookStore, fitting: (Int) -> TermSize?) {
        if pinch == nil {
            hiding?.cancel()
            pinch = TermPinch(base: look.points)
            show(columns, look: look)
        } else if columns != self.columns {
            self.columns = columns
            drawn = look.points
        }
        if pinch?.pinch(magnification) == true { Feedback.shared.touch(.tap) }
        read(fitting)
    }

    /// A gesture starts over a screen `columns` wide. That is still the one
    /// before while the terminal has not taken the last size asked for.
    private func show(_ columns: Int, look: TermLookStore) {
        if asked == nil || columns != self.columns { drawn = look.points }
        self.columns = columns
    }

    private func read(_ fitting: (Int) -> TermSize?) {
        guard let points = pinch?.points else { return }
        let whole = TermPinch.fitting(points) { fitting($0) != nil }
        reading = fitting(whole).map { Reading(size: $0, points: whole) }
    }

    /// The fingers lifted.
    func finish(look: TermLookStore, fitting: (Int) -> TermSize?) {
        guard let pinch else { return }
        self.pinch = nil
        take(TermPinch.fitting(pinch.points) { fitting($0) != nil }, look: look, fitting: fitting)
    }

    /// Back to the default size, for a double tap.
    func reset(columns: Int, look: TermLookStore, fitting: (Int) -> TermSize?) {
        show(columns, look: look)
        take(TermPinch.fitting(TermTextSize.standard) { fitting($0) != nil }, look: look, fitting: fitting)
    }

    private func take(_ points: Int, look: TermLookStore, fitting: (Int) -> TermSize?) {
        look.points = points
        let size = fitting(points)
        reading = size.map { Reading(size: $0, points: points) }
        hiding?.cancel()
        hiding = Task { [weak self] in
            try? await Task.sleep(for: Self.linger)
            if !Task.isCancelled { self?.reading = nil }
        }
        waiting?.cancel()
        asked = size.map { $0.cols != columns } == true ? points : nil
        guard asked != nil else { return }
        waiting = Task { [weak self] in
            try? await Task.sleep(for: Self.patience)
            if !Task.isCancelled { self?.asked = nil }
        }
    }
}
