#if DEBUG
import SheprdFleetLog
import SheprdRemoteCore
import SwiftUI

/// What agents show with Luau, in each look, and the states around it.
struct CatalogComponentViews: View {
    @State private var components = ChatComponents()

    var body: some View {
        CatalogPageScroll {
            CatalogSection(title: "Card", note: "The look when the agent picks none.") { card("card") }
            CatalogSection(title: "Quiet") { card("quiet") }
            CatalogSection(title: "Tiles") { card("tiles") }
            CatalogSection(title: "Instrument") { card("instrument") }
            CatalogSection(title: "Without a card", note: "Gets a frame that says what it is.") {
                ChatComponentCard(component: components.component("loose", source: ComponentSamples.loose))
            }
            CatalogSection(title: "Stopped", note: "The message names the line.") {
                ChatComponentCard(component: components.component("broken", source: ComponentSamples.broken))
            }
            CatalogSection(title: "Diagram · flowchart", note: "A closed mermaid or DOT fence, drawn as the desktop draws it. Tap to zoom.") {
                diagram(DiagramSamples.flowchart)
            }
            CatalogSection(title: "Diagram · sequence") { diagram(DiagramSamples.sequence) }
            CatalogSection(title: "Diagram · while it streams", note: "Code until the fence closes, so it never jumps.") {
                diagram(DiagramSamples.flowchart, closed: false)
            }
            CatalogSection(title: "Diagram · a kind not drawn", note: "Stays code, as on the desktop.") {
                diagram(DiagramSamples.pie)
            }
        }
    }

    @ViewBuilder
    private func diagram(_ source: String, closed: Bool = true) -> some View {
        if FenceDiagram.draws(language: "mermaid", source: source, closed: closed) {
            DiagramFenceCard(language: "mermaid", text: source)
        } else {
            CodeBlock(language: "mermaid", text: source)
        }
    }

    private func card(_ look: String) -> some View {
        ChatComponentCard(component: components.component(look, source: ComponentSamples.release(look: look)))
    }
}

/// Components an agent could have written.
enum ComponentSamples {
    static func release(look: String) -> String {
        """
        local ui = require("@sheprd/ui")
        local prs = {
          { number = "#2201", title = "Voice notes keep their timing", ci = "Passed", tone = "success", size = "+214" },
          { number = "#2203", title = "Faster sync on slow links", ci = "Running", tone = "warning", size = "+1,092" },
          { number = "#2206", title = "Status marks in the sidebar", ci = "Failed", tone = "danger", size = "+87" },
        }
        return sheprd.mod {
          init = function() return { picked = { true, false, false }, how = "Merge", note = "", tab = "Open" } end,
          update = function(state, msg)
            if msg == "go" then
              local chosen = {}
              for i, pr in prs do if state.picked[i] then table.insert(chosen, pr.number) end end
              return state, { sheprd.send(state.how .. " " .. table.concat(chosen, ", "), { prs = chosen, how = state.how, note = state.note }) }
            elseif type(msg) == "number" then state.picked[msg] = not state.picked[msg]
            else state[msg.id] = msg.value end
            return state
          end,
          view = function(state)
            local rows = {}
            for i, pr in prs do
              rows[i] = { pr.number, pr.title, ui.badge { text = pr.ci, tone = pr.tone }, msg = i, selected = state.picked[i] }
            end
            return ui.card { title = "Ready to merge", icon = "pull-request", look = "\(look)",
              ui.row { gap = "small",
                ui.metric { value = "214", label = "passed", tone = "success" },
                ui.metric { value = "2", label = "failed", tone = "danger" },
                ui.metric { value = "6 min", label = "median" } },
              ui.tabs { id = "tab", value = state.tab, options = { "Open", "Merged" } },
              ui.table { columns = { { title = "PR", width = 0.4 }, { title = "Title", width = 2 }, "CI" }, rows = rows },
              ui.chart { label = "CI minutes", unit = "min", points = {
                { label = "Mon", value = 6 }, { label = "Tue", value = 7 }, { label = "Wed", value = 5 },
                { label = "Thu", value = 11, tone = "danger" }, { label = "Fri", value = 6 } } },
              footer = {
                ui.input { id = "note", value = state.note, placeholder = "Add a note" },
                ui.select { id = "how", value = state.how, options = { "Merge", "Squash" } },
                ui.button { label = "Use these", msg = "go", tone = "accent", filled = true },
              },
            }
          end,
        }
        """
    }

    static let loose = """
    local ui = require("@sheprd/ui")
    return sheprd.mod {
      init = function() return { count = 3, on = true } end,
      update = function(state, msg)
        if msg == "toggle" then state.on = not state.on else state[msg.id] = msg.value end
        return state
      end,
      view = function(state)
        return ui.column { gap = "normal",
          ui.meter { label = "Disk on studio", value = 0.86, tone = "warning" },
          ui.slider { id = "count", label = "Jobs at once", value = state.count, min = 1, max = 8, step = 1 },
          ui.toggle { label = "Stop on the first failure", on = state.on, msg = "toggle" },
          ui.code { text = "just test --jobs " .. state.count, language = "sh" },
          ui.link { label = "How jobs are split", url = "https://sheprd.org/docs" },
        }
      end,
    }
    """

    static let broken = """
    local ui = require("@sheprd/ui")
    return sheprd.mod {
      view = function()
        return ui.text { text = missing.name }
      end,
    }
    """
}

/// Diagrams an agent could have written; Android's `DiagramSamples` holds
/// the same, so the pictures compare.
enum DiagramSamples {
    static let flowchart = """
    flowchart TD
      P[iPhone app] -->|prompt| R(Relay)
      R --> D{Desktop}
      D -->|diagram call| F[sheprd-fleet-ffi]
      F -->|SVG| P
      D --> T[Terminal]
    """

    static let sequence = """
    sequenceDiagram
      participant Phone
      participant Computer
      participant Agent
      Phone->>Computer: Prompt with a screenshot
      Computer->>Agent: Prompt and picture path
      Agent-->>Computer: Answer with a diagram
      Computer-->>Phone: Transcript
    """

    static let pie = """
    pie title Time in CI
      "Tests" : 62
      "Build" : 30
      "Lint" : 8
    """
}

extension PaneKey {
    static let componentsSample = PaneKey(device: "sample", pane: "components")
}

extension Transcript {
    /// The simulator loop's `-sampleChat components`.
    static let componentsSample: Transcript = {
        var transcript = Transcript(agent: "Claude Code")
        transcript.status = .idle
        transcript.entries = [
            Entry(id: 1, kind: .user(text: "Which pull requests can go in today's release?", files: 0)),
            Entry(id: 2, kind: .agent(text: "Three are open. Pick the ones to take, and I'll merge them in order.")),
            Entry(id: 3, kind: .agent(text: "```\(ComponentFence.language)\n\(ComponentSamples.release(look: "card"))\n```")),
        ]
        return transcript
    }()
}
#endif
