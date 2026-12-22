import Foundation

/// A terminal's raw output, the live socket's `term_bytes` message, for a
/// phone that runs its own emulator and asked with `term_attach`
/// (`crates/sheprd-remote-control/src/native/live/term_bytes.rs`).
public struct TermBytes: Codable, Hashable, Sendable {
    public var pane: String
    /// Every byte sent on this attach up to the end of `data`; the phone
    /// acknowledges it with `term_ack` once applied, which gives the
    /// computer that much credit back. It starts again at zero with each
    /// `term_attach` after a reconnect.
    public var seq: UInt64
    /// Reset the emulator, then apply `data`: the first paint, and a fresh
    /// one after the phone fell behind or the size changed.
    public var reset: Bool
    /// Base64 on the wire.
    public var data: Data
    /// The size the paint is for, on a `reset` only; the terminal keeps
    /// another size while the desktop holds it.
    public var columns: Int?
    public var rows: Int?

    public init(pane: String, seq: UInt64, reset: Bool, data: Data, columns: Int? = nil, rows: Int? = nil) {
        self.pane = pane
        self.seq = seq
        self.reset = reset
        self.data = data
        self.columns = columns
        self.rows = rows
    }
}

/// What a terminal followed as bytes (`ComputerLink.attachBytes`) yields.
public enum TermPaneEvent: Hashable, Sendable {
    case bytes(TermBytes)
    /// This terminal has no raw output (Herdr 1): follow it with
    /// `LiveView.term` and `term_screen` instead. The stream ends.
    case unsupported
    /// The computer could not go on with it, saying why. The stream ends.
    case ended(String)
}

extension Home {
    /// The live socket's `capabilities` this app understands.
    public enum Capability {
        /// `term_attach` and `term_bytes`.
        public static let termBytes = "term_bytes"
    }

    /// Whether the computer streams terminals' raw output; without it the
    /// phone keeps `term_screen`.
    public var streamsTermBytes: Bool { (capabilities ?? []).contains(Capability.termBytes) }
}
