import Foundation

/// One pane followed as raw output (`term_attach`) by every window that
/// shows it. The phone has one live socket per computer and the computer
/// one view per pane on it, so a second attach would take the first's
/// place; the windows share one instead, and each applies the same bytes
/// to its own emulator.
///
/// - **Size:** the terminal takes the fewest columns and the fewest rows
///   any of the windows asked for, so each shows all of it. When the window
///   that held it small goes, it grows back.
/// - **Joining:** a window that joins needs a whole paint, so it gets
///   nothing until the next `reset`; attaching again asks for one.
/// - **Credit:** the computer hears what the slowest window applied, so no
///   window's backlog grows past the computer's own limit.
///
/// `ComputerLink` owns the socket and does the sending; this says what.
struct TermByteStream {
    private struct Reader {
        var size: TermSize
        let continuation: AsyncStream<TermPaneEvent>.Continuation
        /// Got a paint, and so every byte after it.
        var painted = false
        var acked: UInt64 = 0
    }

    private var readers: [UUID: Reader] = [:]
    /// The `seq` last handed on, and the one last acknowledged.
    private var delivered: UInt64 = 0
    private var acked: UInt64 = 0

    var isEmpty: Bool { readers.isEmpty }

    /// The size every window can show whole, nil without any.
    var size: TermSize? {
        guard let cols = readers.values.map(\.size.cols).min(), let rows = readers.values.map(\.size.rows).min()
        else { return nil }
        return TermSize(cols: cols, rows: rows)
    }

    func contains(_ reader: UUID) -> Bool { readers[reader] != nil }

    /// A window follows the pane at `size`; attach (again) to paint it.
    mutating func join(_ reader: UUID, size: TermSize, continuation: AsyncStream<TermPaneEvent>.Continuation) {
        readers.updateValue(Reader(size: size, continuation: continuation), forKey: reader)?.continuation.finish()
    }

    /// A window's room changed; whether that changes the terminal's size.
    mutating func resize(_ reader: UUID, to size: TermSize) -> Bool {
        guard readers[reader] != nil else { return false }
        let before = self.size
        readers[reader]?.size = size
        return self.size != before
    }

    /// A window let go, which ends its stream; whether it was following.
    mutating func leave(_ reader: UUID) -> Bool {
        guard let left = readers.removeValue(forKey: reader) else { return false }
        left.continuation.finish()
        return true
    }

    /// Hands `bytes` to every window that has a paint to add them to.
    mutating func deliver(_ bytes: TermBytes) {
        // A paint whose count went back is a new attach's, after a reconnect.
        if bytes.reset, bytes.seq < delivered { restart() }
        delivered = bytes.seq
        for id in readers.keys {
            if bytes.reset { readers[id]?.painted = true }
            guard let reader = readers[id], reader.painted else { continue }
            reader.continuation.yield(.bytes(bytes))
        }
    }

    /// A window applied everything through `seq`. One past what was handed
    /// on is from before a reconnect and says nothing.
    mutating func applied(_ reader: UUID, through seq: UInt64) {
        guard seq <= delivered else { return }
        readers[reader]?.acked = seq
    }

    /// The `seq` to acknowledge now, or nil when the computer knows it: what
    /// every painted window applied. Without one, bytes had nobody to go to
    /// and count as applied, or a computer waiting for them would never
    /// paint the window that joins.
    mutating func dueAck() -> UInt64? {
        let lowest = readers.values.filter(\.painted).map(\.acked).min() ?? delivered
        guard lowest > acked else { return nil }
        acked = lowest
        return lowest
    }

    /// A new socket: the count starts again, and every window waits for
    /// the paint.
    mutating func restart() {
        delivered = 0
        acked = 0
        for id in readers.keys {
            readers[id]?.painted = false
            readers[id]?.acked = 0
        }
    }

    /// Ends every window's stream, with `event` last if the computer said why.
    mutating func end(with event: TermPaneEvent? = nil) {
        for reader in readers.values {
            if let event { reader.continuation.yield(event) }
            reader.continuation.finish()
        }
        readers = [:]
    }
}
