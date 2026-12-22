import Foundation
import SheprdRemoteCore
import SheprdTerminal
import Testing

/// Input typed while the computer is out of reach (`TermSendQueue`).
struct TermWaitingInputTests {
    let start = ContinuousClock.now
    func at(_ seconds: Double) -> TermEcho.Instant { start + .seconds(seconds) }

    private func offline() -> TermSendQueue {
        var queue = TermSendQueue()
        queue.link(up: false, at: at(0))
        return queue
    }

    /// Everything the queue lets go of, in order.
    private func drain(_ queue: inout TermSendQueue, at now: TermEcho.Instant) -> [TermInput.Send] {
        var sent: [TermInput.Send] = []
        while let batch = queue.popNext(at: now) {
            sent.append(batch.send)
            queue.delivered(at: now)
        }
        return sent
    }

    @Test func waitsInOrderAndLeavesWhenBackInTime() {
        var queue = offline()
        let step1 = queue.enqueue([.keys(["l", "s"])], at: at(0))
        #expect(step1)
        let step2 = queue.enqueue([.paste("some text")], at: at(1))
        #expect(step2)
        let step3 = queue.enqueue([.keys(["enter"])], at: at(2))
        #expect(step3)
        #expect(queue.phase == .waiting)
        #expect(queue.echo.waitingText == "ls⏎")
        let step4 = queue.popNext(at: at(3))
        #expect(step4 == nil)
        queue.link(up: true, at: at(30))
        #expect(drain(&queue, at: at(30)) == [.keys(["l", "s"]), .paste("some text"), .keys(["enter"])])
    }

    @Test func ageIsTheOldestInputs() {
        var queue = offline()
        queue.enqueue([.keys(["a"])], at: at(0))
        queue.enqueue([.keys(["b"])], at: at(29))
        queue.link(up: true, at: at(31))
        #expect(queue.phase == .held(.stale))
        let step5 = queue.popNext(at: at(31))
        #expect(step5 == nil)
    }

    @Test func holdsWhileStillOffline() {
        var queue = offline()
        queue.enqueue([.keys(["a"])], at: at(0))
        #expect(!queue.isOverdue(at: at(30)))
        queue.expire(at: at(30))
        #expect(queue.phase == .waiting)
        queue.expire(at: at(31))
        #expect(queue.phase == .held(.stale))
        // Sending needs the link; asking early changes nothing.
        queue.release(at: at(32))
        #expect(queue.phase == .held(.stale))
        queue.link(up: true, at: at(33))
        let step6 = queue.popNext(at: at(33))
        #expect(step6 == nil)
        queue.enqueue([.keys(["b"])], at: at(34))
        queue.release(at: at(40))
        #expect(drain(&queue, at: at(40)) == [.keys(["a", "b"])])
    }

    @Test func whatWasSentByHandCountsAsTypedThen() {
        var queue = offline()
        queue.enqueue([.keys(["a"])], at: at(0))
        queue.link(up: true, at: at(60))
        queue.release(at: at(60))
        queue.link(up: false, at: at(61))
        queue.link(up: true, at: at(70))
        #expect(drain(&queue, at: at(70)) == [.keys(["a"])])
    }

    @Test func aRequestThatNeverLeftGoesBackFirstWithItsAge() {
        var queue = TermSendQueue()
        queue.enqueue([.keys(["a"])], at: at(0))
        let step7 = queue.popNext(at: at(0))
        #expect(step7 != nil)
        queue.enqueue([.keys(["b"])], at: at(20))
        queue.unsent()
        #expect(queue.phase == .waiting)
        #expect(queue.echo.waitingText == "ab")
        var late = queue
        late.link(up: true, at: at(31))
        #expect(late.phase == .held(.stale))
        queue.link(up: true, at: at(25))
        #expect(drain(&queue, at: at(25)) == [.keys(["a"]), .keys(["b"])])
    }

    @Test func aRequestThatMayHaveArrivedIsNeverSentAgain() {
        var queue = TermSendQueue()
        queue.enqueue([.keys(["y"])], at: at(0))
        _ = queue.popNext(at: at(0))
        queue.enqueue([.keys(["enter"])], at: at(1))
        queue.enqueue([.paste("long")], at: at(1), tag: 7)
        let step8 = queue.lost()
        #expect(step8 == [7])
        #expect(queue.phase == .held(.unsure))
        #expect(queue.echo.text == "⏎")
        // However soon the link is back.
        queue.link(up: false, at: at(2))
        queue.link(up: true, at: at(3))
        let step9 = queue.popNext(at: at(3))
        #expect(step9 == nil)
        queue.release(at: at(4))
        #expect(drain(&queue, at: at(4)) == [.keys(["enter"]), .paste("long")])
    }

    @Test func aLostRequestWithNothingBehindItHoldsNothing() {
        var queue = TermSendQueue()
        queue.enqueue([.paste("x")], at: at(0), tag: 3)
        _ = queue.popNext(at: at(0))
        let step10 = queue.lost()
        #expect(step10 == [3])
        #expect(queue.phase == .ready)
        #expect(queue.isEmpty)
        queue.enqueue([.keys(["b"])], at: at(1))
        let step11 = queue.popNext(at: at(1))
        #expect(step11?.send == .keys(["b"]))
    }

    @Test func isBoundedWhileNothingLeaves() {
        var queue = offline()
        let fits = String(repeating: "x", count: TermSendQueue.maxWaiting - 1)
        let step12 = queue.enqueue([.paste(fits)], at: at(0))
        #expect(step12)
        let step13 = queue.enqueue([.keys(["a", "b"])], at: at(1))
        #expect(!step13)
        #expect(queue.pending == [.init(send: .paste(fits))])
        let step14 = queue.enqueue([.keys(["a"])], at: at(1))
        #expect(step14)
        let step15 = queue.enqueue([.keys(["b"])], at: at(1))
        #expect(!step15)
        // Full, a character can still be taken back.
        let step16 = queue.enqueue([.keys(["backspace"])], at: at(2))
        #expect(step16)
        #expect(queue.pending == [.init(send: .paste(fits))])
        // Online, long pastes go as before.
        var online = TermSendQueue()
        let step17 = online.enqueue([.paste(fits), .paste(fits)], at: at(0))
        #expect(step17)
    }

    @Test func takingEverythingBackHoldsNothing() {
        var queue = offline()
        queue.enqueue([.keys(["a"])], at: at(0))
        queue.expire(at: at(31))
        queue.enqueue([.keys(["backspace"])], at: at(32))
        #expect(queue.isEmpty)
        #expect(queue.phase == .waiting)
    }

    @Test func discardingLeavesNothingToSend() {
        var queue = offline()
        queue.enqueue([.keys(["a"]), .paste("p")], at: at(0), tag: 1)
        queue.expire(at: at(31))
        let step18 = queue.failAll()
        #expect(step18 == [1])
        #expect(queue.echo.text.isEmpty)
        queue.link(up: true, at: at(32))
        #expect(queue.phase == .ready)
        let step19 = queue.popNext(at: at(32))
        #expect(step19 == nil)
    }

    @Test func discardedWhileARequestIsOutStaysDiscarded() {
        var queue = TermSendQueue()
        queue.enqueue([.keys(["a"])], at: at(0))
        _ = queue.popNext(at: at(0))
        _ = queue.failAll()
        queue.unsent()
        queue.link(up: true, at: at(1))
        let step20 = queue.popNext(at: at(1))
        #expect(step20 == nil)
    }

    @Test func onlyAClientErrorSaysTheKeysWereNotTaken() {
        #expect([400, 403, 404, 409, 429].allSatisfy(TermSendFailure.refuses(status:)))
        #expect(![408, 500, 502, 503, 504].contains(where: TermSendFailure.refuses(status:)))
    }

    @Test func onlyFailuresToConnectProveNothingLeft() {
        func failure(_ code: URLError.Code, began: Bool = true) -> TermSendFailure {
            TermSendFailure(URLError(code), began: began, refused: false)
        }
        #expect(failure(.timedOut, began: false) == .unsent)
        #expect(failure(.cannotConnectToHost) == .unsent)
        for code in [URLError.Code.timedOut, .networkConnectionLost, .notConnectedToInternet, .cancelled] {
            #expect(failure(code) == .unsure)
        }
        #expect(TermSendFailure(URLError(.badServerResponse), began: true, refused: true) == .refused)
    }
}

struct TermProgramTests {
    private func program(_ pane: String = "p1", job: String? = nil, agent: String? = nil, panes: [String] = ["p1"]) throws -> TermProgram {
        let list = panes.map { id in
            let job = id == "p1" ? job.map { #","job":\#($0)"# } ?? "" : ""
            return #"{"pane":"\#(id)","focused":true\#(job)}"#
        }.joined(separator: ",")
        let agent = agent.map { #","agent":\#($0)"# } ?? ""
        let json = #"{"tab":"t1","label":"zsh","focused":true,"zoomed":false,"panes":[\#(list)]\#(agent)}"#
        return TermProgram(pane: pane, in: [try JSONDecoder().decode(Home.TerminalRow.self, from: Data(json.utf8))])
    }
    private let claude = #"{"name":"claude","status":"working","pane":"p1"}"#
    private let codex = #"{"name":"codex","status":"working","pane":"p1"}"#
    private let vim = #"{"state":"running","command":"vim"}"#
    private let idle = #"{"state":"idle"}"#

    @Test func endsWithThePaneTheAgentOrTheCommand() throws {
        #expect(try program().ended(in: TermProgram(pane: "p1", in: [])))
        #expect(try program(agent: claude).ended(in: program()))
        #expect(try program(agent: claude).ended(in: program(agent: codex)))
        #expect(try program(job: vim).ended(in: program(job: idle)))
    }

    /// The command ended while the request was out, before it failed.
    @Test func inputKeepsTheProgramItWasTypedFor() throws {
        let now = ContinuousClock.now
        var queue = TermSendQueue()
        queue.enqueue([.keys(["d"])], at: now, program: try program(job: vim))
        _ = queue.popNext(at: now)
        queue.enqueue([.keys(["d"])], at: now, program: try program(job: vim))
        // Typed for the shell since: never one request with vim's.
        queue.enqueue([.keys(["l"])], at: now, program: try program(job: idle))
        #expect(queue.pending.count == 2)
        var unsent = queue
        unsent.unsent()
        _ = queue.lost()
        for queue in [queue, unsent] {
            #expect(try queue.outlived(by: program(job: idle)))
            #expect(try !queue.outlived(by: program(job: vim)))
        }
        var shell = TermSendQueue()
        shell.enqueue([.keys(["l"])], at: now, program: try program(job: idle))
        #expect(try !shell.outlived(by: program(job: idle)))
    }

    @Test func goesOnWhenNothingSaysItEnded() throws {
        #expect(try !program(agent: claude).ended(in: program(agent: claude)))
        #expect(try !program(job: vim).ended(in: program(job: vim)))
        // Not said, or started from the waiting shell.
        #expect(try !program(job: vim).ended(in: program()))
        #expect(try !program(job: idle).ended(in: program(job: vim)))
        #expect(!TermProgram(pane: "p1", in: []).ended(in: TermProgram(pane: "p1", in: [])))
        // The tab names another pane's agent as the most pressing.
        let other = #"{"name":"codex","status":"blocked","pane":"p2"}"#
        #expect(try !program(agent: claude, panes: ["p1", "p2"]).ended(in: program(agent: other, panes: ["p1", "p2"])))
    }
}

struct TermCursorDragTests {
    let cell = CGSize(width: 8, height: 16)

    @Test func stepsOncePerCellAndKeepsTheRest() {
        var drag = TermCursorDrag()
        drag.begin(at: .zero)
        let step21 = drag.move(to: CGPoint(x: 7, y: 0), cell: cell)
        #expect(step21.isEmpty)
        let step22 = drag.move(to: CGPoint(x: 12, y: 0), cell: cell)
        #expect(step22 == ["right"])
        let step23 = drag.move(to: CGPoint(x: 16, y: 0), cell: cell)
        #expect(step23 == ["right"])
        let step24 = drag.move(to: CGPoint(x: -8, y: 0), cell: cell)
        #expect(step24 == ["left", "left", "left"])
        let step25 = drag.move(to: CGPoint(x: -8, y: 33), cell: cell)
        #expect(step25 == ["down", "down"])
        let step26 = drag.move(to: CGPoint(x: -8, y: 15), cell: cell)
        #expect(step26 == ["up"])
    }

    @Test func aWaveringSidewaysDragNeverReachesUp() {
        var drag = TermCursorDrag()
        drag.begin(at: .zero)
        var keys: [String] = []
        for step in 1...40 { keys += drag.move(to: CGPoint(x: Double(step) * 4, y: Double(step) * -2), cell: cell) }
        #expect(keys == Array(repeating: "right", count: 20))
    }

    @Test func boundsAJumpAndDropsTheRest() {
        var drag = TermCursorDrag()
        drag.begin(at: .zero)
        let step27 = drag.move(to: CGPoint(x: 80_000, y: 0), cell: cell).count == TermCursorDrag.maxSteps
        #expect(step27)
        let step28 = drag.move(to: CGPoint(x: 80_000, y: 0), cell: cell)
        #expect(step28.isEmpty)
        let step29 = drag.move(to: CGPoint(x: Double.infinity, y: 0), cell: cell)
        #expect(step29.isEmpty)
        let step30 = drag.move(to: CGPoint(x: 80_008, y: 0), cell: .zero)
        #expect(step30.isEmpty)
    }

    @Test func withoutABeginningTheFirstPointIsOne() {
        var drag = TermCursorDrag()
        let step31 = drag.move(to: CGPoint(x: 100, y: 0), cell: cell)
        #expect(step31.isEmpty)
        let step32 = drag.move(to: CGPoint(x: 108, y: 0), cell: cell)
        #expect(step32 == ["right"])
        drag.end()
        let step33 = drag.move(to: CGPoint(x: 200, y: 0), cell: cell)
        #expect(step33.isEmpty)
    }
}
