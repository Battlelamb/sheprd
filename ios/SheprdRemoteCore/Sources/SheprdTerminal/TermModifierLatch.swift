import SheprdRemoteCore

/// The key row's ctrl, alt, and shift. A tap on ctrl or alt holds it for
/// the next key, a second tap soon after locks it until it is tapped again,
/// and shift stays until it is tapped off, for runs of shift+arrows.
public struct TermModifierLatch: Equatable, Sendable {
    public typealias Modifiers = TermInput.Modifiers
    public typealias Instant = ContinuousClock.Instant

    /// How soon a second tap must come to lock.
    public static let doubleTap: Duration = .milliseconds(350)
    /// The modifiers a double tap locks.
    private static let lockable: Modifiers = [.ctrl, .alt]

    /// What applies to the next key, the locked ones included.
    public private(set) var active: Modifiers = []
    public private(set) var locked: Modifiers = []
    /// When each held modifier was tapped, by its raw value.
    private var tapped: [Int: Instant] = [:]

    public init() {}

    public mutating func tap(_ modifier: Modifiers, at now: Instant) {
        let first = tapped.removeValue(forKey: modifier.rawValue)
        guard active.contains(modifier) else {
            active.insert(modifier)
            tapped[modifier.rawValue] = now
            return
        }
        if !locked.contains(modifier), Self.lockable.contains(modifier), let first, now - first <= Self.doubleTap {
            locked.insert(modifier)
        } else {
            active.remove(modifier)
            locked.remove(modifier)
        }
    }

    /// A key took the held modifiers: only the locked ones and shift stay.
    public mutating func keyPressed() {
        active = afterKey
        tapped = tapped.filter { active.contains(Modifiers(rawValue: $0.key)) }
    }

    /// What stays held once a key is pressed.
    public var afterKey: Modifiers { active.afterKey.union(locked) }

    /// The terminal was left: nothing waits for a key there any more.
    public mutating func leave() {
        locked = []
        keyPressed()
    }

    /// Typed text as requests. The keyboard has already applied its own
    /// shift. A held modifier is for the first character, a locked one for
    /// each of them.
    public func sends(for text: String) -> [TermInput.Send] {
        let held = active.subtracting(.shift)
        let locked = locked.subtracting(.shift)
        guard !locked.isEmpty else { return TermInput.sends(for: text, modifiers: held) }
        let keys = text.enumerated().compactMap { TermInput.key(for: $1, modifiers: $0 == 0 ? held : locked) }
        return stride(from: 0, to: keys.count, by: TermInput.maxKeys).map {
            .keys(Array(keys[$0..<min($0 + TermInput.maxKeys, keys.count)]))
        }
    }
}
