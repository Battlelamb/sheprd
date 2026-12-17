import Foundation
import Darwin
import SheprdRemoteCore
@testable import SheprdRemote

@main
struct Paired {
    static func cpu() -> UInt64 { clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) }
    static func wall() -> UInt64 { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) }
    @MainActor static func main() async {
        for scale in [20,100] {
            UserDefaults.standard.set(scale, forKey:"demoScale")
            let now = Date()
            var chats = [ChatItem](), terminals = [TerminalItem]()
            for host in DemoFleet.machines(now: now) {
                for w in host.home?.workspaces ?? [] {
                    chats += w.chats.map { ChatItem(computer: host.computer, workspace: w, chat: $0) }
                    terminals += w.terminals.filter { $0.agent != nil }.map { TerminalItem(computer: host.computer, workspace: w, terminal: $0) }
                }
            }
            let sample = chats[0]
            var chat = sample.chat
            chat.unread = !sample.unread
            let changed = ChatItem(computer: sample.computer, workspace: sample.workspace, chat: chat)
            let plan = LuauAgents.Preparation(cache:nil)
            await plan.prepare()
            precondition(plan.ready)
            for i in 0..<50 {
                var prior: [HomeListState] = []
                var builders: [HomeListBuilder] = []
                for engine in 0...1 {
                    let builder = HomeListBuilder()
                    if engine == 1 { builder.luau = LuauAgents(preparation: plan) }
                    builders.append(builder)
                }
                for phase in 0...2 {
                    chats[0] = phase == 2 ? changed : sample
                    var states = [HomeListState?](repeating:nil,count:2)
                    for engine in ((i + phase) % 2 == 0 ? [0,1] : [1,0]) {
                        let builder = builders[engine]
                        let a = wall(), b = cpu()
                        let groups = HomeRow.sections(.priority, chats: chats, agents: terminals)
                        let value = builder.state(groups, sort: .priority, folded: { _ in false }, showsComputer: true, unpaired: [], now: now, pullRequest: { _ in nil })
                        let thread = cpu() - b, elapsed = wall() - a
                        precondition(value.contents.count == 4 * scale)
                        if let luau = builder.luau { precondition(luau.rowsDrawn == 4 * scale + (phase == 2 ? 1 : 0) && luau.failures == 0) }
                        if phase > 0 {
                            let replaced = value.contents.filter { prior[engine].contents[$0.key] !== $0.value }.count
                            precondition(replaced == (phase == 2 ? 1 : 0))
                        }
                        states[engine] = value
                        if i >= 4 { print("PAIR", scale * 4, i, phase, engine, thread, elapsed) }
                    }
                    prior = states.compactMap { $0 }
                    precondition(prior[0].arrangement == prior[1].arrangement)
                    for (id, content) in prior[0].contents { precondition(content.looks(like: prior[1].contents[id]!)) }
                }
            }
        }
    }
}
