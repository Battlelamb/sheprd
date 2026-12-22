import Foundation
import SheprdRemoteCore

/// Pending outgoing terminal requests paired with `TermEcho`: batches
/// adjacent keys up to `TermInput.maxKeys`, and cancels an unsent printable
/// character locally when a plain backspace arrives before it is sent.
///
/// While the computer is out of reach what is typed waits here, in memory
/// only. It leaves by itself when the link is back within `patience` of the
/// oldest input; after that, or after a request that may have arrived, it
/// is held until the person sends or discards it, so stale keys never run
/// by surprise.
public struct TermSendQueue: Sendable {
    public struct Batch: Equatable, Sendable {
        public var send: TermInput.Send
        public var tag: Int?

        public init(send: TermInput.Send, tag: Int? = nil) {
            self.send = send
            self.tag = tag
        }
    }

    /// Why input waits for the person rather than for the link.
    public enum Hold: Equatable, Sendable {
        /// It waited longer than `patience`.
        case stale
        /// A request before it may or may not have reached the computer.
        case unsure
    }

    public enum Phase: Equatable, Sendable {
        /// Input leaves as it comes.
        case ready
        /// The link is down: input leaves once it is back in time.
        case waiting
        /// Input leaves only when the person says so.
        case held(Hold)
    }

    /// How old waiting input may be and still leave by itself.
    public static let patience: Duration = .seconds(30)
    /// The most UTF-8 bytes of new input taken while nothing can leave.
    public static let maxWaiting = 4 * 1024

    private struct Item: Sendable {
        var batch: Batch
        /// When its oldest input was typed.
        var typedAt: TermEcho.Instant
        /// What ran in the pane then, which the input was meant for.
        var program: TermProgram?
    }

    private var items: [Item] = []
    /// The batch `popNext` gave out, until its outcome is known.
    private var inFlight: Item?
    private var hold: Hold?
    /// Whether the computer can be reached, as last told.
    public private(set) var linked = true
    public private(set) var echo = TermEcho()

    public init() {}

    public var pending: [Batch] { items.map(\.batch) }
    public var isEmpty: Bool { items.isEmpty }

    public var phase: Phase {
        if let hold { return .held(hold) }
        return linked ? .ready : .waiting
    }

    /// How many keys have not left yet.
    public var pendingKeys: Int {
        items.reduce(0) { if case let .keys(keys) = $1.batch.send { $0 + keys.count } else { $0 } }
    }

    /// Queues `sends` at `now`. A plain `"backspace"` cancels the trailing
    /// queued printable character locally instead of sending both; once a
    /// character has left in a request, backspace is queued normally to
    /// delete it on the terminal. Answers false, taking none of it, when
    /// nothing can leave now and it would not fit in `maxWaiting`.
    /// `program` is what runs in the pane as it is typed.
    @discardableResult
    public mutating func enqueue(_ sends: [TermInput.Send], at now: TermEcho.Instant, tag: Int? = nil, program: TermProgram? = nil) -> Bool {
        guard accepts(sends, tag: tag) else { return false }
        for (index, send) in sends.enumerated() {
            let batchTag = index == sends.count - 1 ? tag : nil
            switch send {
            case let .keys(keys) where batchTag == nil:
                for key in keys {
                    if key == "backspace", cancelLastQueuedPrintable(at: now) { continue }
                    echo.queue(.keys([key]), at: now)
                    append([key], tag: nil, at: now, for: program)
                }
            case let .keys(keys):
                echo.queue(.keys(keys), at: now)
                append(keys, tag: batchTag, at: now, for: program)
            case let .paste(text):
                echo.queue(.paste(text), at: now)
                items.append(Item(batch: Batch(send: .paste(text), tag: batchTag), typedAt: now, program: program))
            }
        }
        if items.isEmpty { hold = nil }
        return true
    }

    /// Removes and returns the next batch to send, marking its entries in
    /// flight in `echo`; nil while nothing may leave.
    public mutating func popNext(at now: TermEcho.Instant) -> Batch? {
        guard phase == .ready, !items.isEmpty else { return nil }
        let item = items.removeFirst()
        inFlight = item
        switch item.batch.send {
        case let .keys(keys): echo.sending(keys.count, at: now)
        case .paste: echo.sending(1, at: now)
        }
        return item.batch
    }

    public mutating func delivered(at now: TermEcho.Instant) {
        inFlight = nil
        echo.delivered(at: now)
    }

    public mutating func settle(at now: TermEcho.Instant) {
        echo.settle(at: now)
    }

    // MARK: Waiting

    /// The computer can be reached again, or no longer. Input that waited
    /// past `patience` is held rather than sent.
    public mutating func link(up: Bool, at now: TermEcho.Instant) {
        if up, isOverdue(at: now) { hold = .stale }
        linked = up
    }

    /// Whether input still waiting for the link has waited past `patience`.
    public func isOverdue(at now: TermEcho.Instant) -> Bool {
        guard phase == .waiting, let oldest = items.first?.typedAt else { return false }
        return now - oldest > Self.patience
    }

    /// Holds what `isOverdue`, so it stops waiting for the link.
    public mutating func expire(at now: TermEcho.Instant) {
        if isOverdue(at: now) { hold = .stale }
    }

    /// The request given out certainly never left: it goes back first in
    /// line, as old as it was, to wait for the link.
    public mutating func unsent() {
        linked = false
        guard let item = inFlight else { return }
        inFlight = nil
        items.insert(item, at: 0)
        echo.unsent()
    }

    /// The request given out may have reached the computer, so it is never
    /// sent again, and what follows it is held. Returns the tags of every
    /// paste no longer sure to arrive whole.
    public mutating func lost() -> [Int] {
        var tags = [inFlight?.batch.tag].compactMap { $0 }
        inFlight = nil
        echo.lost()
        for index in items.indices {
            if let tag = items[index].batch.tag { tags.append(tag) }
            items[index].batch.tag = nil
        }
        if !items.isEmpty { hold = .unsure }
        return tags
    }

    /// Whether any unsent input was typed for a program that has ended, now
    /// that `current` runs in the pane.
    public func outlived(by current: TermProgram) -> Bool {
        items.contains { $0.program?.ended(in: current) == true }
    }

    /// The person chose to send what is held: it counts as typed `now`.
    /// Nothing while the link is down, when it could only wait again.
    public mutating func release(at now: TermEcho.Instant) {
        guard linked, hold != nil else { return }
        hold = nil
        for index in items.indices { items[index].typedAt = now }
    }

    /// Drops every unsent batch and clears `echo`, returning the tags of
    /// dropped batches that had completion callbacks. A request already out
    /// is given up on too: should it turn out unsent, it stays dropped.
    public mutating func failAll() -> [Int] {
        let tags = [inFlight?.batch.tag].compactMap { $0 } + items.compactMap(\.batch.tag)
        inFlight = nil
        items.removeAll()
        hold = nil
        echo.clear()
        return tags
    }

    // MARK: Batches

    private func accepts(_ sends: [TermInput.Send], tag: Int?) -> Bool {
        guard phase != .ready else { return true }
        // Taking a character back always fits.
        if tag == nil, sends == [.keys(["backspace"])], lastIsCancellable { return true }
        let waiting = items.reduce(0) { $0 + Self.bytes($1.batch.send) }
        return sends.reduce(waiting) { $0 + Self.bytes($1) } <= Self.maxWaiting
    }

    private static func bytes(_ send: TermInput.Send) -> Int {
        switch send {
        case let .keys(keys): keys.reduce(0) { $0 + $1.utf8.count }
        case let .paste(text): text.utf8.count
        }
    }

    private var lastIsCancellable: Bool {
        guard let last = items.last?.batch, last.tag == nil, case let .keys(keys) = last.send, let key = keys.last
        else { return false }
        return TermEcho.isCancellableKey(key)
    }

    private mutating func cancelLastQueuedPrintable(at now: TermEcho.Instant) -> Bool {
        guard lastIsCancellable, var last = items.last, case var .keys(keys) = last.batch.send else { return false }
        keys.removeLast()
        if keys.isEmpty {
            items.removeLast()
        } else {
            last.batch.send = .keys(keys)
            items[items.count - 1] = last
        }
        echo.cancelLastQueued(at: now)
        return true
    }

    private mutating func append(_ keys: [String], tag: Int?, at now: TermEcho.Instant, for program: TermProgram?) {
        if var last = items.last, last.batch.tag == nil, last.program == program, case let .keys(existing) = last.batch.send,
           existing.count + keys.count <= TermInput.maxKeys {
            last.batch = Batch(send: .keys(existing + keys), tag: tag)
            items[items.count - 1] = last
        } else {
            items.append(Item(batch: Batch(send: .keys(keys), tag: tag), typedAt: now, program: program))
        }
    }
}
