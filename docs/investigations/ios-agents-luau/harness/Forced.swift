import Foundation
import Darwin
import SheprdRemoteCore
@testable import SheprdRemote

@main
struct Handoff {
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
            let cache = URL.temporaryDirectory.appending(path: UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: cache) }
            let seed = LuauAgents.Preparation(cache:cache)
            await seed.prepare()
            precondition(seed.ready)
            for i in 0..<24 {
                let mode = i%2 == 0 ? "compiled" : "cached"
                let plan = LuauAgents.Preparation(cache:mode == "compiled" ? nil : cache)
                let builder = HomeListBuilder()
                let luau = LuauAgents(preparation:plan)
                builder.luau = luau
                func model() -> HomeListState {
                    let groups = HomeRow.sections(.priority, chats: chats, agents: terminals)
                    return builder.state(groups, sort: .priority, folded: { _ in false }, showsComputer: true, unpaired: [], now: now, pullRequest: { _ in nil })
                }
                let a = wall(), b = cpu()
                let native = model()
                let tCPU = cpu()-b, tWall = wall()-a
                precondition(luau.rowsDrawn==0 && native.contents.count==scale*4)
                let c = wall()
                await plan.prepare()
                let wait = wall()-c
                precondition(plan.ready && luau.failures==0 && luau.cacheHit == (mode == "cached"))
                let d = wall(), e = cpu()
                let bound = model()
                let extraCPU = cpu()-e, extraWall = wall()-d
                precondition(bound.arrangement==native.arrangement && luau.rowsDrawn==scale*4)
                for (id, item) in native.contents {
                    precondition(item !== bound.contents[id] && item.looks(like: bound.contents[id]!))
                }
                if i>=4 { print("HANDOFF",scale*4,mode,i,tCPU,tWall,wait,extraCPU,extraWall) }
            }
        }
    }
}
