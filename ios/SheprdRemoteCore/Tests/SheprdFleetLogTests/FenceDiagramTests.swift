@testable import SheprdFleetLog
import Testing

@Suite struct FenceDiagramTests {
    @Test func drawsAClosedMermaidFenceAsAnSVG() throws {
        let source = "graph LR\n  phone[Phone] --> relay --> desktop"
        let diagram = try #require(FenceDiagram.render(language: "Mermaid", source: source, dark: true))
        #expect(diagram.svg.hasPrefix("<svg"))
        #expect(diagram.svg.contains(">Phone</text>"))
        #expect(diagram.width > 0 && diagram.height > 0)
    }

    @Test func drawsIsCheapAndTheLibraryDecides() {
        let pie = "pie title Pets\n  \"Dogs\" : 3"
        // Routed to the card without drawing; the library then keeps it code.
        #expect(FenceDiagram.draws(language: "mermaid", source: pie, closed: true))
        #expect(FenceDiagram.kept(language: "mermaid", source: pie, dark: false) == nil)
        #expect(FenceDiagram.render(language: "mermaid", source: pie, dark: false) == nil)
        #expect(FenceDiagram.kept(language: "mermaid", source: pie, dark: false) == .some(nil))
        let long = "graph TD\n" + String(repeating: "  a --> b\n", count: 2_000)
        #expect(!FenceDiagram.draws(language: "mermaid", source: long, closed: true))
        #expect(!FenceDiagram.draws(language: "mermaid", source: "  \n ", closed: true))
    }

    @Test func keepsTheNewestAnswersPastTheBound() {
        // Its own cache, as the shared one is in use by the other tests.
        var cache = FenceDiagram.Cache()
        let keys = (0...FenceDiagram.maxKept).map { FenceDiagram.Key(language: "mermaid", source: "\($0)", dark: true) }
        for key in keys { cache.keep(nil, for: key) }
        cache.keep(nil, for: keys.last!)
        #expect(cache.answers.count == FenceDiagram.maxKept)
        #expect(cache.answers[keys[0]] == nil)
        #expect(cache.answers[keys[1]] != nil)
        #expect(cache.answers[keys.last!] != nil)
    }

    @Test func aStreamingFenceStaysCode() {
        #expect(!FenceDiagram.draws(language: "mermaid", source: "graph LR\n  a --> b", closed: false))
    }

    @Test func otherFencesStayCode() {
        #expect(!FenceDiagram.draws(language: "swift", source: "let a = 1", closed: true))
        #expect(!FenceDiagram.draws(language: nil, source: "graph LR\n  a --> b", closed: true))
        #expect(FenceDiagram.render(language: "mermaid", source: "not a diagram", dark: false) == nil)
    }

    @Test func recognizesTheDesktopsDiagramLanguages() {
        for language in ["mermaid", "DOT", "graphviz", "gv"] {
            #expect(FenceDiagram.isDiagram(language))
        }
        #expect(!FenceDiagram.isDiagram("html"))
    }
}
