#if DEBUG
import Foundation
import QuartzCore
import UIKit

/// Measures scrolling Home: `-homeBench YES` waits for launch to settle,
/// then scrolls Home's list end to end at a steady speed, timing every
/// frame as `PullRequestsBench` does. Run it on the demo, made as large
/// as a busy fleet with `-demoScale N`, and with `-demoChurn YES` to have
/// the computers report every 0.3 s as live ones do while agents work.
/// The results go to the log (`HOME_BENCH`) and to
/// `Documents/home-bench.json`.
@MainActor
enum HomeBench {
    static func runIfAsked() async {
        guard UserDefaults.standard.bool(forKey: "homeBench") else { return }
        try? await Task.sleep(for: .seconds(4))
        guard let list = list() else { return report(["error": "no list"]) }
        let passes = max(UserDefaults.standard.integer(forKey: "homeBenchPasses"), 4)
        let scroll = await FrameClock().scroll(list, passes: passes, pointsPerSecond: 3000)
        var metrics: [String: Any] = [
            "list": String(describing: type(of: list)),
            "contentHeight": Double(list.contentSize.height),
            "maxFramesPerSecond": Double(list.window?.windowScene?.screen.maximumFramesPerSecond ?? 0),
            "frames": Double(scroll.frames), "hitches": Double(scroll.hitches),
            "hitchMsPerS": scroll.hitchRatio, "worstFrameMs": scroll.worst * 1000,
            "medianFrameMs": scroll.median * 1000, "seconds": scroll.seconds,
        ]
        if let home = (list as? UITableView)?.delegate as? HomeListController {
            metrics["engine"] = home.luau == nil ? "swift" : "luau"
            metrics["layoutPrefetched"] = home.layoutPrefetched
            metrics["firstPopulationUsedLuau"] = home.firstPopulationUsedLuau
            metrics["layoutCacheHit"] = home.luau?.cacheHit ?? false
            metrics["layoutReady"] = home.luau?.preparation.ready ?? false
            metrics["layoutRevision"] = home.luau?.preparation.layoutRevision
            metrics["engineSetupMs"] = home.engineSetupMs
            metrics["luauRows"] = home.luau?.rowsDrawn ?? 0
            metrics["fallbacks"] = home.luau?.failures ?? 0
            metrics["firstPopulationMs"] = home.firstPopulationMs
            metrics["agents"] = home.state.contents.count
        }
        report(metrics)
    }

    /// Home's list: the tallest scroll view on screen.
    private static func list() -> UIScrollView? {
        let window = UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
        var found: [UIScrollView] = []
        func walk(_ view: UIView) {
            guard !view.isHidden, view.alpha > 0 else { return }
            if let list = view as? UIScrollView, list.contentSize.height > list.bounds.height { found.append(list) }
            view.subviews.forEach(walk)
        }
        window.map(walk)
        return found.max { $0.contentSize.height < $1.contentSize.height }
    }

    private static func report(_ fields: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys]) else { return }
        print("HOME_BENCH \(String(decoding: data, as: UTF8.self))")
        try? data.write(to: URL.documentsDirectory.appending(path: "home-bench.json"))
    }
}
#endif
