// Exercise the real event sequences with a recording sink. No event is posted.
import CoreGraphics
import Foundation

enum Refusal: Error { case accessibility, invalid(String), failed(String) }
struct Permissions { var accessibility = true }
func display() -> (width: Int, scale: Double) { (1280, 1) }
func askForAccessibility() { fatalError("unexpected permission prompt") }
func require(_ allowed: (Permissions) -> Bool, refusal: Refusal, ask: () -> Void) throws {
    precondition(allowed(Permissions()))
}

private final class Recorder {
    var events: [CGEvent] = []
    let stopAt: Int
    init(_ stopAt: Int) { self.stopAt = stopAt }
    lazy var gate: InputGate = InputGate { [unowned self] event in
        self.events.append(event)
        if self.events.count == self.stopAt { self.gate.cancel() }
    }
    var types: [CGEventType] { events.map(\.type) }

    func cancelled(_ action: () throws -> [String: Any]) {
        do {
            _ = try action()
            fatalError("action should have stopped")
        } catch Refusal.failed("Input stopped") {
        } catch {
            fatalError("unexpected refusal: \(error)")
        }
    }
}

@main struct InputStop {
    static func main() throws {
        precondition(Takeover.mask(accessibility: false) == nil)
        let mask = Takeover.mask(accessibility: true)
        precondition(mask?.contains([.keyDown, .flagsChanged, .mouseMoved]) == true)
        precondition(Takeover.isLocal(source: nil) && Takeover.isLocal(source: 0))
        precondition(!Takeover.isLocal(source: Int64(getpid())))
        let point = ["x": 14, "y": 18]
        let shortcut = Recorder(2)
        shortcut.cancelled { try key(["key": "q", "modifiers": ["cmd", "shift"]], gate: shortcut.gate) }
        precondition(shortcut.events.map { $0.getIntegerValueField(.keyboardEventKeycode) } == [55, 56, 56, 55])
        precondition(shortcut.events.last?.flags.isEmpty == true)
        let dragStop = Recorder(4)
        dragStop.cancelled { try drag(["from_x": 0, "from_y": 0, "to_x": 100, "to_y": 100], gate: dragStop.gate) }
        precondition(dragStop.types == [.mouseMoved, .leftMouseDown, .leftMouseDragged, .leftMouseDragged, .leftMouseUp])
        precondition(dragStop.events.last?.location == CGPoint(x: 20, y: 20))
        let clicks = Recorder(2)
        clicks.cancelled { try click(["x": 14, "y": 18, "count": 3], gate: clicks.gate) }
        precondition(clicks.types == [.mouseMoved, .leftMouseDown, .leftMouseUp])
        let wheel = Recorder(1)
        wheel.cancelled { try scroll(["x": 14, "y": 18, "delta_y": 1], gate: wheel.gate) }
        precondition(wheel.types == [.mouseMoved])
        let text = Recorder(1)
        text.cancelled { try type(["text": "ab"], gate: text.gate) }
        precondition(text.types == [.keyDown, .keyUp])
        text.cancelled { try move(point, gate: text.gate) }
        precondition(text.events.count == 2)
        print("Stop cancels shortcuts, drags, multiple clicks, scrolling, text and movement, releasing held input.")
    }
}
