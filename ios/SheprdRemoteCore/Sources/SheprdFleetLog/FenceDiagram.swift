import Foundation
import Synchronization

/// A chat's closed Mermaid or Graphviz DOT fence as an SVG, drawn by the
/// desktop's own diagram crate through `sheprd-fleet-ffi`
/// (`crates/sheprd-fleet-ffi/src/diagram.rs`). A fence it does not draw
/// (another kind, one that does not parse, or one past the desktop's caps)
/// answers nil and stays code.
public struct FenceDiagram: Equatable, Sendable {
    /// The picture, on a clear background, in the light or dark palette.
    public let svg: String
    public let width: Double
    public let height: Double

    /// The fence languages drawn, as the desktop's `diagram::is_diagram`.
    public static let languages: Set<String> = ["mermaid", "dot", "graphviz", "gv"]
    /// Bytes of a fence drawn, as the desktop's `diagram::MAX_SOURCE`.
    public static let maxSource = 16 * 1024
    /// Diagrams kept, light and dark counted apart: a long chat's worth.
    static let maxKept = 64

    public static func isDiagram(_ language: String?) -> Bool {
        language.map { languages.contains($0.lowercased()) } ?? false
    }

    /// Whether a fence goes to a diagram card rather than a code cell:
    /// closed, as one still streaming stays code until its closing line
    /// arrives, a diagram language, and within the size cap. Cheap, as rows
    /// are sized with it; the card draws off the main thread and shows the
    /// code until then, and for good when the library refuses it.
    public static func draws(language: String?, source: String, closed: Bool) -> Bool {
        closed && isDiagram(language) && source.utf8.count <= maxSource
            && source.contains(where: { !$0.isWhitespace })
    }

    /// What drawing `source` answered before, without drawing it: nil when
    /// it was not drawn yet, `.some(nil)` when it stays code.
    public static func kept(language: String, source: String, dark: Bool) -> FenceDiagram?? {
        let key = Key(language: language.lowercased(), source: source, dark: dark)
        return cache.withLock { $0.answers[key] }
    }

    /// `source` drawn as a diagram, or nil to show it as code. Blocking:
    /// call it off the main thread. Answers are kept, misses too, so a fence
    /// is parsed and laid out once.
    public static func render(language: String?, source: String, dark: Bool) -> FenceDiagram? {
        guard let language, isDiagram(language) else { return nil }
        let key = Key(language: language.lowercased(), source: source, dark: dark)
        if let kept = cache.withLock({ $0.answers[key] }) { return kept }
        let drawn = draw(key)
        cache.withLock { $0.keep(drawn, for: key) }
        return drawn
    }

    struct Key: Hashable {
        let language: String
        let source: String
        let dark: Bool
    }

    /// The answers, the oldest dropped first past `maxKept`.
    struct Cache {
        var answers: [Key: FenceDiagram?] = [:]
        var order: [Key] = []

        mutating func keep(_ answer: FenceDiagram?, for key: Key) {
            if answers.updateValue(answer, forKey: key) == nil { order.append(key) }
            while order.count > FenceDiagram.maxKept {
                answers.removeValue(forKey: order.removeFirst())
            }
        }
    }

    private struct Request: Encodable {
        var call = "diagram"
        let language: String
        let source: String
        let dark: Bool
    }

    private struct Answer: Decodable {
        let svg: String
        let width: Double
        let height: Double
    }

    private static let cache = Mutex(Cache())

    private static func draw(_ key: Key) -> FenceDiagram? {
        guard key.source.utf8.count <= maxSource else { return nil }
        let request = Request(language: key.language, source: key.source, dark: key.dark)
        guard let data = try? FleetLogFFI.call(request),
              let answer = try? JSONDecoder().decode(Answer.self, from: data),
              answer.width > 0, answer.height > 0
        else { return nil }
        return FenceDiagram(svg: answer.svg, width: answer.width, height: answer.height)
    }
}
