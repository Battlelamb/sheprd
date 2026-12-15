import Foundation
import MoonKit

let defaults = UserDefaults(suiteName: "MoonC1c8-\(UUID().uuidString)")!
let script = "agents"
print(Bundle.main.bundleURL)
for i in 0..<5 {
 let start = Date()
 let cache = MoonTemplate<[String]>(cache: MoonTemplateCache(screen: script, schema: i < 3 ? 1 : 2), defaults:defaults) { root in
    print("compile", root.kind, root.problems)
    return root.children.first?.children.compactMap{$0.string("key")}
 }
 print("cache", cache.cacheHit, cache.layout ?? [], Date().timeIntervalSince(start)*1000)
}
