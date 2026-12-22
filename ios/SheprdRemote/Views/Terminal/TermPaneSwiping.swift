import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import UIKit

/// A terminal, and the ones beside it that a sideways swipe goes to
/// (`TermPaneSwipe`). A swipe changes what shows here rather than opening
/// another screen, so Back returns to where the person came from.
struct TerminalScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.terminalSwiped) private var swiped
    let key: PaneKey
    let title: String
    /// Where a swipe went; nil on the terminal this was opened for.
    @State private var place: TermPaneNeighbors.Place?
    /// Kept up from one terminal to the next.
    @State private var keyboard = false

    var body: some View {
        let pane = PaneKey(device: key.device, pane: place?.pane ?? key.pane)
        let neighbors = neighbors(of: pane)
        TerminalPane(key: pane, route: key, title: place?.title ?? title, neighbors: neighbors, keyboard: $keyboard) { step in
            guard let next = neighbors[step] else { return }
            if let swiped {
                swiped(PaneKey(device: key.device, pane: next.pane), next.title)
            } else {
                place = next
            }
        }
        // Each terminal has a screen of its own: the last lets go of its
        // pane, its waiting input, and its selection as the next opens.
        .id(pane)
        // Opened again, from a notification or a chip, while elsewhere.
        .onChange(of: model.termOpens[key]) { place = nil }
        .onChange(of: key) { place = nil }
        .onChange(of: pane, initial: true) { model.agents.swiped[key] = pane == key ? nil : pane }
        .onDisappear { keyboard = false }
    }

    private func neighbors(of pane: PaneKey) -> TermPaneNeighbors {
        let items = model.fleet.terminalItems.filter { $0.computer.device == pane.device }
        guard let workspace = items.first(where: { $0.terminal.panes.contains { $0.pane == pane.pane } })?.workspace.id else {
            return TermPaneNeighbors()
        }
        return TermPaneNeighbors(of: pane.pane, in: items.filter { $0.workspace.id == workspace }.map(\.terminal))
    }
}

extension EnvironmentValues {
    /// Takes a swipe to another terminal, where a selection rather than a
    /// stack says which one shows (the iPad's sidebar).
    @Entry var terminalSwiped: ((PaneKey, String) -> Void)?
}

/// Whether a sideways swipe is under way, for the gestures beside it.
@MainActor
final class TermSwipeState {
    var swiping = false
}

/// Lets a sideways swipe on the terminal slide it aside for the one beside
/// it, which shows as waiting until it is there. One terminal is open at a
/// time.
struct TermPaneSwiping: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let neighbors: TermPaneNeighbors
    let look: TermLook
    let state: TermSwipeState
    /// Zoomed in, pinching, or selecting: the drag is not a swipe.
    let blocked: () -> Bool
    /// Something typed would be lost by leaving: the terminal springs back.
    let holds: () -> Bool
    let go: (TermPaneSwipe.Step) -> Void
    @State private var swipe: TermPaneSwipe?
    @State private var offset: CGFloat = 0
    @State private var width: CGFloat = 0
    /// Letting go took the swipe: it is on its way over.
    @State private var leaving = false
    @State private var dots = true

    /// How long the dots stay after the swipe.
    private static let linger: Duration = .milliseconds(1500)

    func body(content: Content) -> some View {
        content
            .overlay {
                if let swipe, offset != 0 { beside(swipe.step).offset(x: swipe.step == .next ? width : -width) }
            }
            .offset(x: offset)
            .clipped()
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            .gesture(TermSwipeGesture(swipe: starts, began: began, changed: changed, ended: ended))
            .overlay(alignment: .bottom) {
                if neighbors.count > 1 {
                    TermPaneDots(count: neighbors.count, index: neighbors.index)
                        .padding(.bottom, Tokens.Space.m)
                        .opacity(dots ? 1 : 0)
                        .animation(.easeOut(duration: Tokens.Motion.quick), value: dots)
                        .allowsHitTesting(false)
                }
            }
            .task(id: swipe == nil) {
                dots = true
                guard swipe == nil else { return }
                try? await Task.sleep(for: Self.linger)
                if !Task.isCancelled { dots = false }
            }
            .onDisappear { state.swiping = false }
            .accessibilityElement(children: .contain)
            .accessibilityActions {
                if neighbors.next != nil { Button("Next Terminal") { step(.next) } }
                if neighbors.previous != nil { Button("Previous Terminal") { step(.previous) } }
            }
    }

    private func beside(_ step: TermPaneSwipe.Step) -> some View {
        VStack(spacing: Tokens.Space.m) {
            ProgressView()
            if let title = neighbors[step]?.title { Text(verbatim: title).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(look.paper)
        .environment(\.colorScheme, look.scheme)
        .accessibilityHidden(true)
    }

    private func step(_ step: TermPaneSwipe.Step) {
        if !holds() { go(step) }
    }

    /// The swipe a drag that far makes, if any.
    private func starts(_ start: CGPoint, _ moved: CGSize, _ window: CGFloat) -> TermPaneSwipe? {
        guard !leaving, !blocked() else { return nil }
        return TermPaneSwipe(from: start, moved: moved, window: window, width: width, hasPrevious: neighbors.previous != nil, hasNext: neighbors.next != nil)
    }

    private func began(_ swipe: TermPaneSwipe) {
        self.swipe = swipe
        state.swiping = true
    }

    private func changed(_ translation: CGFloat) {
        guard let swipe, !reduceMotion else { return }
        offset = swipe.offset(translation)
    }

    /// `velocity` is nil for a touch taken away, which never moves on.
    private func ended(_ translation: CGFloat, _ velocity: CGFloat?) {
        guard let swipe else { return }
        let commits = velocity.map { swipe.commits(translation, velocity: $0) } == true && !holds()
        guard commits else { return settle() }
        Feedback.shared.touch(.select)
        guard !reduceMotion else {
            settle()
            return go(swipe.step)
        }
        leaving = true
        withAnimation(.timingCurve(Tokens.Easing.standard, duration: Tokens.Motion.quick)) {
            offset = swipe.step == .next ? -width : width
        } completion: {
            leaving = false
            // Typed on a hardware keyboard while it slid.
            guard !holds() else { return settle() }
            go(swipe.step)
            settle(animated: false)
        }
    }

    private func settle(animated: Bool = true) {
        state.swiping = false
        guard animated, offset != 0 else {
            offset = 0
            swipe = nil
            return
        }
        withAnimation(.spring(duration: Tokens.Motion.quick)) { offset = 0 } completion: {
            if !state.swiping { swipe = nil }
        }
    }
}

/// A one-finger pan that begins only as `TermPaneSwipe` says, and that the
/// scrolling under it, the notches, and the content's back gesture wait for;
/// it fails at once on any other drag, so they start as they always do.
private struct TermSwipeGesture: UIGestureRecognizerRepresentable {
    /// Where the finger went down in the window, how far it moved, and the
    /// window's width.
    let swipe: (CGPoint, CGSize, CGFloat) -> TermPaneSwipe?
    let began: (TermPaneSwipe) -> Void
    let changed: (CGFloat) -> Void
    let ended: (CGFloat, CGFloat?) -> Void

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
            other is UIPanGestureRecognizer && !(other is UIScreenEdgePanGestureRecognizer)
        }

        /// SwiftUI's own gestures share one recognizer, which would take the
        /// touch for itself; those beside this one ask `TermSwipeState`.
        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
            !(other is UIPanGestureRecognizer || other is UILongPressGestureRecognizer)
        }
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> TermSwipeRecognizer {
        let recognizer = TermSwipeRecognizer()
        recognizer.maximumNumberOfTouches = 1
        recognizer.delegate = context.coordinator
        recognizer.starts = swipe
        return recognizer
    }

    func updateUIGestureRecognizer(_ recognizer: TermSwipeRecognizer, context: Context) {
        recognizer.starts = swipe
    }

    func handleUIGestureRecognizerAction(_ recognizer: TermSwipeRecognizer, context: Context) {
        let translation = recognizer.translation(in: recognizer.view?.window).x
        switch recognizer.state {
        case .began:
            guard let swipe = recognizer.swipe else { return }
            began(swipe)
            changed(translation)
        case .changed: changed(translation)
        case .ended: ended(translation, recognizer.velocity(in: recognizer.view?.window).x)
        case .cancelled, .failed: ended(translation, nil)
        default: break
        }
    }
}

/// A pan that waits until the finger has moved far enough to tell which way
/// it goes, as `UIPanGestureRecognizer` asks after its first few points.
private final class TermSwipeRecognizer: UIPanGestureRecognizer {
    var starts: (CGPoint, CGSize, CGFloat) -> TermPaneSwipe? = { _, _, _ in nil }
    /// What this touch turned out to be.
    private(set) var swipe: TermPaneSwipe?
    private var from: CGPoint?

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesBegan(touches, with: event)
        // A second finger pinches.
        if from != nil || touches.count > 1 {
            if state == .possible { state = .failed }
        } else {
            from = touches.first?.location(in: nil)
        }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        if swipe == nil, state == .possible {
            guard let from, let window = view?.window, let at = touches.first?.location(in: nil) else { return }
            let moved = CGSize(width: at.x - from.x, height: at.y - from.y)
            guard hypot(moved.width, moved.height) >= TermPaneSwipe.slop else { return }
            swipe = starts(from, moved, window.bounds.width)
            guard swipe != nil else {
                state = .failed
                return
            }
        }
        super.touchesMoved(touches, with: event)
    }

    override func reset() {
        super.reset()
        swipe = nil
        from = nil
    }
}
