import Foundation
import Synchronization

extension Tunnel {
    /// Records after the handshake, as `sheprd-tunnel`'s `record` module
    /// writes them: `flags ‖ length (u16, big-endian) ‖ data ‖ zeros`,
    /// padded to 256-byte buckets, encrypted with Noise's transport keys.
    /// A sender sets `rekey` on the record after which it rekeys (every
    /// 2^20 records or ten minutes); `close` ends one direction.
    public final class Transport: Sendable {
        public static let pad = 256
        public static let maxData = 16 * 1024
        public static let rekeyRecords: UInt64 = 1 << 20
        public static let rekeyAfter: Duration = .seconds(10 * 60)
        public static let recordLengths = (Noise.tagLength + pad)...(((header + maxData + pad - 1) / pad) * pad + Noise.tagLength)
        static let rekeyFlag: UInt8 = 0b01
        static let closeFlag: UInt8 = 0b10
        static let header = 3

        public enum Opened: Equatable {
            case data(Data)
            case closed
        }

        private struct State {
            var send: Noise.CipherState
            var receive: Noise.CipherState
            var rekeyed: ContinuousClock.Instant?
            var sent: UInt64 = 0
            var sending = true
            var receiving = true
        }

        // Aliases share both counters. A failed open closes both directions atomically.
        private let state: Mutex<State>

        init(send: Noise.CipherState, receive: Noise.CipherState) {
            state = Mutex(State(send: send, receive: receive))
        }

        /// Seals `data` (at most `maxData` bytes) as one record, rekeying
        /// after it when due.
        public func seal(_ data: Data) throws -> Data {
            try seal(data, now: .now)
        }

        func seal(_ data: Data, now: ContinuousClock.Instant) throws -> Data {
            guard data.count <= Self.maxData else { throw Failure.frameTooLong }
            return try state.withLock { state in
                guard state.sending else { throw Failure.closed }
                let since = state.rekeyed ?? now
                state.rekeyed = since
                let due = state.sent + 1 >= Self.rekeyRecords || now - since >= Self.rekeyAfter
                let record = try Self.seal(&state.send, flags: due ? Self.rekeyFlag : 0, data)
                if due {
                    try state.send.rekey()
                    state.sent = 0
                    state.rekeyed = now
                } else {
                    state.sent += 1
                }
                return record
            }
        }

        /// The final outgoing record. The peer may still send.
        public func sealClose() throws -> Data {
            try state.withLock { state in
                guard state.sending else { throw Failure.closed }
                let record = try Self.seal(&state.send, flags: Self.closeFlag, Data())
                state.sending = false
                return record
            }
        }

        private static func seal(_ send: inout Noise.CipherState, flags: UInt8, _ data: Data) throws -> Data {
            let length = UInt16(data.count)
            let padded = ((Self.header + data.count + Self.pad - 1) / Self.pad) * Self.pad
            var plain = Data([flags, UInt8(length >> 8), UInt8(length & 0xff)]) + data
            plain.append(Data(count: padded - plain.count))
            return try send.encrypt(plain, ad: Data())
        }

        /// Opens one record. Anything changed, replayed, reordered, or
        /// padded with other than zeros is refused and ends the tunnel.
        public func open(_ record: Data) throws -> Opened {
            try state.withLock { state in
                do {
                    guard state.receiving else { throw Failure.closed }
                    let opened = try Self.openRecord(&state.receive, record)
                    if case .closed = opened { state.receiving = false }
                    return opened
                } catch {
                    state.receiving = false
                    state.sending = false
                    throw error
                }
            }
        }

        private static func openRecord(_ receive: inout Noise.CipherState, _ record: Data) throws -> Opened {
            guard Self.recordLengths.contains(record.count) else { throw Failure.malformed }
            let plain: Data
            do {
                plain = try receive.decrypt(record, ad: Data())
            } catch {
                throw Failure.record
            }
            let bytes = [UInt8](plain)
            guard bytes.count >= Self.header, bytes.count % Self.pad == 0 else { throw Failure.malformed }
            let flags = bytes[0]
            let length = Int(bytes[1]) << 8 | Int(bytes[2])
            let rest = bytes[Self.header...]
            guard flags & ~(Self.rekeyFlag | Self.closeFlag) == 0,
                  length <= rest.count, length <= Self.maxData,
                  rest.dropFirst(length).allSatisfy({ $0 == 0 })
            else { throw Failure.malformed }
            if flags & Self.closeFlag != 0 { return .closed }
            let data = Data(rest.prefix(length))
            if flags & Self.rekeyFlag != 0 { try receive.rekey() }
            return .data(data)
        }
    }

    /// Framing on the relay's byte stream: a big-endian `u16` length, then
    /// that many bytes.
    public enum Frame {
        public static func encode(_ message: Data) throws -> Data {
            guard message.count <= 65_535 else { throw Failure.frameTooLong }
            return Data([UInt8(message.count >> 8), UInt8(message.count & 0xff)]) + message
        }

        /// Collects bytes as they arrive and gives back whole frames.
        public struct Decoder {
            var buffer = Data()

            public init() {}

            public mutating func push(_ bytes: Data) {
                buffer.append(bytes)
            }

            public mutating func next() -> Data? {
                try? next(lengths: 0...65_535)
            }

            /// Reject an invalid prefix before waiting for its body.
            public mutating func next(lengths: ClosedRange<Int>) throws -> Data? {
                guard buffer.count >= 2 else { return nil }
                let start = buffer.startIndex
                let length = Int(buffer[start]) << 8 | Int(buffer[start + 1])
                guard lengths.contains(length) else { throw Failure.malformed }
                guard buffer.count >= 2 + length else { return nil }
                let frame = Data(buffer[(start + 2)..<(start + 2 + length)])
                buffer = Data(buffer.dropFirst(2 + length))
                return frame
            }
        }
    }
}
