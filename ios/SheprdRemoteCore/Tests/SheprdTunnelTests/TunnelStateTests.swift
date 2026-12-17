import CryptoKit
import Foundation
@testable import SheprdTunnel
import Testing

struct TunnelStateTests {
    private func cipher(_ byte: UInt8) -> Noise.CipherState {
        Noise.CipherState(key: SymmetricKey(data: Data(repeating: byte, count: 32)))
    }

    private func pair() -> (Tunnel.Transport, Tunnel.Transport) {
        (Tunnel.Transport(send: cipher(1), receive: cipher(2)),
         Tunnel.Transport(send: cipher(2), receive: cipher(1)))
    }

    @Test func concurrentFinishAndSealShareState() async throws {
        typealias V = TunnelVectorTests
        let v = try V.load("pairing", as: V.Pairing.self)
        let answer = try V.hex(v.answer)
        let (initiator, _) = try Tunnel.Initiator.pairing(
            local: V.key(v.dialer_static), listenerX25519: V.hex(v.listener_public),
            listenerFingerprint: V.hex(v.listener_fingerprint), route: V.hex(v.route),
            secret: V.hex(v.secret), ephemeral: V.key(v.dialer_ephemeral)
        )
        let transports = await withTaskGroup(of: Tunnel.Transport?.self) { group in
            for _ in 0..<16 { group.addTask { try? initiator.finish(answer: answer).0 } }
            return await group.compactMap { $0 }.reduce(into: [Tunnel.Transport]()) { $0.append($1) }
        }
        #expect(transports.count == 1)
        let transport = try #require(transports.first)
        let records = try await withThrowingTaskGroup(of: Data.self) { group in
            for _ in 0..<64 { group.addTask { try transport.seal(Data([1])) } }
            return try await group.reduce(into: Set<Data>()) { $0.insert($1) }
        }
        #expect(records.count == 64)
    }

    @Test func closeIsDirectional() throws {
        let (a, b) = pair()
        let alias = a
        #expect(try b.open(a.sealClose()) == .closed)
        #expect(throws: Tunnel.Failure.closed) { try alias.sealClose() }
        #expect(throws: Tunnel.Failure.closed) { try alias.seal(Data()) }
        #expect(try a.open(b.seal(Data([7]))) == .data(Data([7])))
        #expect(try a.open(b.sealClose()) == .closed)
        #expect(throws: Tunnel.Failure.closed) { try b.seal(Data()) }
    }

    @Test func openPastCloseIsTerminal() throws {
        let (a, b) = pair()
        let close = try a.sealClose()
        #expect(try b.open(close) == .closed)
        #expect(throws: Tunnel.Failure.closed) { try b.open(close) }
        #expect(throws: Tunnel.Failure.closed) { try b.sealClose() }
    }

    @Test func failedOpenEndsBothDirections() throws {
        func authenticated(_ plain: Data) throws -> Data {
            var raw = cipher(1)
            return try raw.encrypt(plain, ad: Data())
        }
        let cases: [(Data, Tunnel.Failure)] = [
            (Data(count: 271), .malformed),
            (Data(count: 16_657), .malformed),
            (Data(count: 272), .record),
            (try authenticated(Data(count: 255) + Data([1])), .malformed), // Nonzero padding.
            (try authenticated(Data([0, 0x40, 1]) + Data(count: 16_637)), .malformed), // 16,385 bytes.
        ]
        for (record, failure) in cases {
            let (a, b) = pair()
            let good = try a.seal(Data())
            #expect(throws: failure) { try b.open(record) }
            #expect(throws: Tunnel.Failure.closed) { try b.seal(Data()) }
            #expect(throws: Tunnel.Failure.closed) { try b.sealClose() }
            #expect(throws: Tunnel.Failure.closed) { try b.open(good) }
        }
    }

    @Test func recordBoundaries() throws {
        for (length, size) in [(0, 272), (16_384, 16_656)] {
            let (a, b) = pair()
            #expect(throws: Tunnel.Failure.frameTooLong) { try a.seal(Data(count: 16_385)) }
            let data = Data(repeating: 42, count: length)
            let record = try a.seal(data)
            #expect(record.count == size)
            #expect(try b.open(record) == .data(data))
            #expect(throws: Tunnel.Failure.record) { try b.open(record) }
            #expect(throws: Tunnel.Failure.closed) { try b.sealClose() }
        }
    }

    @Test func rejectsLengthPrefixWithoutBody() {
        var answer = Tunnel.Frame.Decoder()
        answer.push(Data([0, 50]))
        #expect(throws: Tunnel.Failure.malformed) { try answer.next(lengths: Tunnel.answerLength...Tunnel.answerLength) }
        var decoder = Tunnel.Frame.Decoder()
        decoder.push(Data([0x41, 0x11]))
        #expect(throws: Tunnel.Failure.malformed) { try decoder.next(lengths: Tunnel.Transport.recordLengths) }
    }
}
