import Foundation

/// What a pane's byte stream delivers to the phone's emulator
/// (docs/ios-terminal-ghostty-spike.md). The live socket's `term_bytes`
/// message becomes one of these: `reset: true` is `.reset`, anything else
/// `.bytes`; a detach or a closed pane is `.ended`.
public enum TermStreamEvent: Equatable, Sendable {
    /// A first paint or a resync: forget the screen, then apply the bytes.
    case reset(Data)
    /// More of the program's output, in order.
    case bytes(Data)
    /// The stream is over; nothing follows.
    case ended
}
