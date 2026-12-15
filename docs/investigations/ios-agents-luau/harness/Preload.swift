import Foundation
import SheprdRemoteCore
@testable import SheprdRemote

@main struct Run {
 @MainActor static func main() {
  let mode = CommandLine.arguments[1]
  let clock = ContinuousClock()
  func ms(_ start: ContinuousClock.Instant) -> Double {
   let d = start.duration(to:clock.now).components
   return Double(d.seconds)*1000+Double(d.attoseconds)/1e15
  }
  UserDefaults.standard.set(20,forKey:"demoScale")
  let t0 = clock.now
  let preparation = mode == "preload" ? LuauAgents.Preparation(prefetch: true) : nil
  let dispatch = ms(t0)
  let now = Date()
  let fleet = DemoFleet.machines(now:now)
  var chats=[ChatItem](), terminals=[TerminalItem]()
  for host in fleet { for w in host.home?.workspaces ?? [] {
   chats += w.chats.map{ChatItem(computer:host.computer,workspace:w,chat:$0)}
   terminals += w.terminals.filter{$0.agent != nil}.map{TerminalItem(computer:host.computer,workspace:w,terminal:$0)}
  }}
  let prepared = preparation?.ready ?? false
  let t=clock.now
  let builder=HomeListBuilder()
  if mode != "swift" { builder.luau=LuauAgents(preparation: preparation) }
  let setup=ms(t)
  let groups=HomeRow.sections(.priority,chats:chats,agents:terminals)
  let data=builder.state(groups,sort:.priority,folded:{_ in false},showsComputer:true,unpaired:[],now:now,pullRequest:{_ in nil})
  let time=ms(t)
  let all=ms(t0)
  if mode != "swift" {precondition(builder.luau?.rowsDrawn == data.contents.count && data.contents.count>0)}
  print(mode, data.contents.count, prepared, builder.luau?.cacheHit ?? false, dispatch, setup, time, all)
 }
}
