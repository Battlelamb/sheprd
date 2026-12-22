import ApplicationServices
import CoreGraphics
import Foundation

/// Where synthetic input goes: the session's event stream, as a person's
/// mouse and keyboard would.
private let tap = CGEventTapLocation.cghidEventTap
/// A pause between events, so apps see them in order. The host waits for
/// it: `MACHINE_TYPE_GAP_MS` in sheprd-control-protocol.
private let gap: useconds_t = 8_000

/// Serialize Stop with each post, never with the delays between events.
/// Only a matching release for an already posted down may bypass cancellation.
final class InputGate: @unchecked Sendable {
    private let lock = NSRecursiveLock()
    private var stopped = false
    private let send: (CGEvent) -> Void

    init(send: @escaping (CGEvent) -> Void = { $0.post(tap: tap) }) {
        self.send = send
    }

    func cancel() { lock.withLock { stopped = true } }

    func post(_ event: CGEvent?) throws {
        guard let event else { throw Refusal.failed("Could not create input event") }
        try lock.withLock {
            guard !stopped else { throw Refusal.failed("Input stopped") }
            send(event)
        }
    }

    func release(_ event: CGEvent) {
        lock.withLock { send(event) }
    }
}

private func trusted() throws {
    try require(\.accessibility, refusal: .accessibility, ask: askForAccessibility)
}

/// Bounds scroll deltas to keep synthetic input bounded.
private let maxScrollDelta = 100
/// Intermediate steps posted between drag endpoints so macOS recognizes drags.
private let dragSteps = 10

private func number(_ value: Any?) -> Double? {
    guard let value = value as? NSNumber else { return nil }
    // NSNumber bridges JSON booleans; reject them for numeric coordinates/deltas.
    if CFGetTypeID(value) == CFBooleanGetTypeID() { return nil }
    let double = value.doubleValue
    return double.isFinite ? double : nil
}

private func integer(_ value: Any?) -> Int? {
    guard let value = value as? NSNumber else { return nil }
    if CFGetTypeID(value) == CFBooleanGetTypeID() { return nil }
    let double = value.doubleValue
    guard double.isFinite, double.rounded(.towardZero) == double,
          double >= Double(Int.min), double < Double(Int.max) else { return nil }
    return Int(double)
}

private func screenPoint(_ rawX: Any?, _ rawY: Any?, op: String) throws -> CGPoint {
    guard let x = number(rawX), let y = number(rawY), x >= 0, y >= 0 else {
        throw Refusal.invalid("\(op) needs non-negative numeric coordinates")
    }
    let scale = display().scale
    return CGPoint(x: x / scale, y: y / scale)
}

func click(_ request: [String: Any], gate: InputGate = InputGate()) throws -> [String: Any] {
    let point = try screenPoint(request["x"], request["y"], op: "click")
    try trusted()
    let right = (request["button"] as? String) == "right"
    let count = min(3, max(1, integer(request["count"]) ?? 1))
    let (down, up, button): (CGEventType, CGEventType, CGMouseButton) = right
        ? (.rightMouseDown, .rightMouseUp, .right)
        : (.leftMouseDown, .leftMouseUp, .left)
    let source = CGEventSource(stateID: .hidSystemState)
    try gate.post(CGEvent(mouseEventSource: source, mouseType: .mouseMoved, mouseCursorPosition: point, mouseButton: button))
    usleep(gap)
    for click in 1...count {
        let press = CGEvent(mouseEventSource: source, mouseType: down, mouseCursorPosition: point, mouseButton: button)
        guard let release = CGEvent(mouseEventSource: source, mouseType: up, mouseCursorPosition: point, mouseButton: button)
        else { throw Refusal.failed("Could not create mouse release") }
        press?.setIntegerValueField(.mouseEventClickState, value: Int64(click))
        release.setIntegerValueField(.mouseEventClickState, value: Int64(click))
        try gate.post(press)
        usleep(gap)
        gate.release(release)
        usleep(gap)
    }
    return [:]
}

/// Moves the pointer to a screen pixel coordinate without clicking.
func move(_ request: [String: Any], gate: InputGate = InputGate()) throws -> [String: Any] {
    let point = try screenPoint(request["x"], request["y"], op: "move")
    try trusted()
    let source = CGEventSource(stateID: .hidSystemState)
    try gate.post(CGEvent(mouseEventSource: source, mouseType: .mouseMoved, mouseCursorPosition: point, mouseButton: .left))
    usleep(gap)
    return [:]
}

/// Scrolls at a screen pixel coordinate. Positive delta_y scrolls down; positive
/// delta_x scrolls right. CoreGraphics uses the opposite sign for line wheels.
func scroll(_ request: [String: Any], gate: InputGate = InputGate()) throws -> [String: Any] {
    let point = try screenPoint(request["x"], request["y"], op: "scroll")
    let deltaX: Int
    if let raw = request["delta_x"] {
        guard let parsed = integer(raw) else {
            throw Refusal.invalid("scroll delta_x must be an integer")
        }
        deltaX = parsed
    } else {
        deltaX = 0
    }
    let deltaY: Int
    if let raw = request["delta_y"] {
        guard let parsed = integer(raw) else {
            throw Refusal.invalid("scroll delta_y must be an integer")
        }
        deltaY = parsed
    } else {
        deltaY = 0
    }
    let scrollRange = -maxScrollDelta...maxScrollDelta
    guard scrollRange.contains(deltaX), scrollRange.contains(deltaY) else {
        throw Refusal.invalid("scroll delta must be between -\(maxScrollDelta) and \(maxScrollDelta)")
    }
    guard deltaX != 0 || deltaY != 0 else {
        throw Refusal.invalid("scroll needs a non-zero delta_x or delta_y")
    }
    try trusted()
    let source = CGEventSource(stateID: .hidSystemState)
    try gate.post(CGEvent(mouseEventSource: source, mouseType: .mouseMoved, mouseCursorPosition: point, mouseButton: .left))
    usleep(gap)
    if let event = CGEvent(
        scrollWheelEvent2Source: source,
        units: .line,
        wheelCount: 2,
        wheel1: Int32(-deltaY),
        wheel2: Int32(-deltaX),
        wheel3: 0
    ) {
        event.location = point
        try gate.post(event)
        usleep(gap)
    }
    return [:]
}

/// Drags with a mouse button held from (from_x, from_y) to (to_x, to_y).
func drag(_ request: [String: Any], gate: InputGate = InputGate()) throws -> [String: Any] {
    let start = try screenPoint(request["from_x"], request["from_y"], op: "drag")
    let end = try screenPoint(request["to_x"], request["to_y"], op: "drag")
    let rawButton = (request["button"] as? String) ?? "left"
    guard rawButton == "left" || rawButton == "right" else {
        throw Refusal.invalid("unknown button \(rawButton)")
    }
    try trusted()
    let right = rawButton == "right"
    let (down, dragged, up, button): (CGEventType, CGEventType, CGEventType, CGMouseButton) = right
        ? (.rightMouseDown, .rightMouseDragged, .rightMouseUp, .right)
        : (.leftMouseDown, .leftMouseDragged, .leftMouseUp, .left)
    let source = CGEventSource(stateID: .hidSystemState)
    try gate.post(CGEvent(mouseEventSource: source, mouseType: .mouseMoved, mouseCursorPosition: start, mouseButton: button))
    usleep(gap)
    guard let release = CGEvent(mouseEventSource: source, mouseType: up, mouseCursorPosition: start, mouseButton: button)
    else { throw Refusal.failed("Could not create drag release") }
    try gate.post(CGEvent(mouseEventSource: source, mouseType: down, mouseCursorPosition: start, mouseButton: button))
    defer {
        // Releasing at the intended destination would complete a cancelled drop.
        gate.release(release)
        usleep(gap)
    }
    usleep(gap)
    for step in 1...dragSteps {
        let fraction = Double(step) / Double(dragSteps)
        let current = CGPoint(
            x: start.x + (end.x - start.x) * fraction,
            y: start.y + (end.y - start.y) * fraction
        )
        try gate.post(CGEvent(mouseEventSource: source, mouseType: dragged, mouseCursorPosition: current, mouseButton: button))
        release.location = current
        usleep(gap)
    }
    return [:]
}

/// Types text as if from a keyboard, whatever the layout: each event
/// carries its characters rather than a key.
func type(_ request: [String: Any], gate: InputGate = InputGate()) throws -> [String: Any] {
    guard let text = request["text"] as? String else { throw Refusal.invalid("type needs text") }
    try trusted()
    let source = CGEventSource(stateID: .hidSystemState)
    for character in text {
        let units = Array(String(character).utf16)
        guard let release = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: false)
        else { throw Refusal.failed("Could not create key release") }
        let press = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: true)
        press?.flags = []
        release.flags = []
        press?.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
        release.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
        try gate.post(press)
        gate.release(release)
        usleep(gap)
    }
    return [:]
}

/// Modifier keys by name: their key codes and the flag each sets.
private let modifierKeys: [String: (code: CGKeyCode, flag: CGEventFlags)] = [
    "cmd": (55, .maskCommand),
    "shift": (56, .maskShift),
    "option": (58, .maskAlternate),
    "control": (59, .maskControl),
    "fn": (63, .maskSecondaryFn),
]

/// Presses one key, with modifiers held: `return`, `tab`, `a`, `cmd`+`q`.
/// Each modifier goes down and comes back up as its own key, as on a real
/// keyboard. Setting only the key's flags left the session believing a
/// modifier was held when a shortcut (such as Window > Fill, `ctrl+fn+f`)
/// swallowed the key's release, so later clicks opened context menus.
func key(_ request: [String: Any], gate: InputGate = InputGate()) throws -> [String: Any] {
    guard let name = (request["key"] as? String)?.lowercased(), let code = keyCodes[name] else {
        throw Refusal.invalid("unknown key")
    }
    var modifiers: [(code: CGKeyCode, flag: CGEventFlags)] = []
    for modifier in (request["modifiers"] as? [String]) ?? [] {
        guard let key = modifierKeys[modifier] else {
            throw Refusal.invalid("unknown modifier \(modifier)")
        }
        modifiers.append(key)
    }
    try trusted()
    let source = CGEventSource(stateID: .hidSystemState)
    var flags = CGEventFlags()
    var releases: [CGEvent] = []
    defer {
        for release in releases.reversed() {
            gate.release(release)
            usleep(gap)
        }
    }
    func press(_ virtualKey: CGKeyCode, adding modifier: CGEventFlags = []) throws {
        guard let release = CGEvent(keyboardEventSource: source, virtualKey: virtualKey, keyDown: false)
        else { throw Refusal.failed("Could not create key release") }
        release.flags = flags
        flags.formUnion(modifier)
        let event = CGEvent(keyboardEventSource: source, virtualKey: virtualKey, keyDown: true)
        event?.flags = flags
        try gate.post(event)
        releases.append(release)
        usleep(gap)
    }
    for modifier in modifiers where !flags.contains(modifier.flag) {
        try press(modifier.code, adding: modifier.flag)
    }
    try press(code)
    return [:]
}

/// Keys by name, at their places on an ANSI keyboard.
let keyCodes: [String: CGKeyCode] = [
    "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9,
    "b": 11, "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19,
    "3": 20, "4": 21, "6": 22, "5": 23, "=": 24, "9": 25, "7": 26, "-": 27, "8": 28,
    "0": 29, "]": 30, "o": 31, "u": 32, "[": 33, "i": 34, "p": 35, "return": 36,
    "l": 37, "j": 38, "'": 39, "k": 40, ";": 41, "\\": 42, ",": 43, "/": 44, "n": 45,
    "m": 46, ".": 47, "tab": 48, "space": 49, "`": 50, "delete": 51, "escape": 53,
    "f17": 64, "f18": 79, "f19": 80, "f20": 90, "f5": 96, "f6": 97, "f7": 98, "f3": 99,
    "f8": 100, "f9": 101, "f11": 103, "f13": 105, "f16": 106, "f14": 107, "f10": 109,
    "f12": 111, "f15": 113, "home": 115, "pageup": 116, "forwarddelete": 117, "f4": 118,
    "end": 119, "f2": 120, "pagedown": 121, "f1": 122, "left": 123, "right": 124,
    "down": 125, "up": 126,
]
