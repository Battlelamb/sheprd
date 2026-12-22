import Accessibility
import SheprdTerminal
import UIKit

/// The cursor's blink (`TermCursorBlink`). A timer draws one frame as the
/// cursor shows or hides, outside the display link, which stays paused, so
/// an idle terminal costs under two frames a second and nothing in between.
/// It stops away from the screen and in the background, and the cursor
/// stays steady with Reduce Motion or Prefer Non-Blinking Cursor on.
extension TermMetalView {
    /// Settings and app states that start or stop the blink.
    func watchBlinkSettings() {
        for name in [UIAccessibility.reduceMotionStatusDidChangeNotification,
                     AccessibilitySettings.prefersNonBlinkingTextInsertionIndicatorDidChangeNotification,
                     UIScene.didEnterBackgroundNotification, UIScene.didActivateNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(blinkAllowedChanged), name: name, object: nil)
        }
    }

    @objc func blinkAllowedChanged() {
        let still = UIAccessibility.isReduceMotionEnabled || AccessibilitySettings.prefersNonBlinkingTextInsertionIndicator
        step(blink.allow(!still && !isAway))
        // What changed while away was not drawn.
        if !isAway, needsBuild { wake() }
    }

    /// Off the screen or in the background, where Metal refuses work.
    var isAway: Bool {
        let state = sceneState()
        return window == nil || state == .background || state == .unattached
    }

    func step(_ step: TermCursorBlink.Step) {
        switch step {
        case .none: return
        case .stop:
            blinkTimer?.invalidate()
            blinkTimer = nil
        case .start:
            blinkTimer?.invalidate()
            let timer = Timer(timeInterval: TermCursorBlink.interval, repeats: true) { [weak self] timer in
                guard self != nil else { return timer.invalidate() }
                MainActor.assumeIsolated { self?.flipCursor() }
            }
            // Lets iOS line it up with other work.
            timer.tolerance = 0.05
            RunLoop.main.add(timer, forMode: .common)
            blinkTimer = timer
        }
        showCursor(blink.shown)
    }

    private func flipCursor() {
        blink.flip()
        showCursor(blink.shown)
    }
}
