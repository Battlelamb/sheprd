package org.sheprd.remote.ui.design.catalog

import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import org.sheprd.model.ComponentFence
import org.sheprd.model.DiagramFence
import org.sheprd.model.Entry
import org.sheprd.model.EntryKind
import org.sheprd.model.MarkdownBlock
import org.sheprd.model.PaneKey
import org.sheprd.model.Transcript
import org.sheprd.model.TranscriptStatus
import org.sheprd.remote.ui.chat.CodeBlock
import org.sheprd.remote.ui.chat.DiagramFenceCard
import org.sheprd.remote.ui.chat.component.ComponentFenceCard
import org.sheprd.remote.ui.chat.component.ComponentKey
import org.sheprd.remote.ui.chat.component.ComponentStore

/** Where debug builds keep `design/components/fixtures` (`app/build.gradle.kts`). */
private const val FIXTURES = "component-fixtures"

/**
 * What agents draw in their messages (`design/components/kit.luau`), run by
 * the same sandbox as in a chat: the four looks, every element, and the
 * states around them.
 */
@Composable
internal fun AgentViewsPage() {
    var sent by remember { mutableStateOf<String?>(null) }
    val store = remember { ComponentStore { _, text -> sent = text } }
    DisposableEffect(store) { onDispose { store.close() } }

    sent?.let { text ->
        CatalogSection("In the message box") { Text(text, style = MaterialTheme.typography.bodySmall) }
    }
    for (look in AgentViewSamples.looks) {
        CatalogSection("Look · $look") { Sample(store, look, AgentViewSamples.release(look)) }
    }
    CatalogSection("Charts and code") { Sample(store, "charts", AgentViewSamples.CHARTS) }
    CatalogSection("Eight columns, scrolling sideways") { Sample(store, "wide", AgentViewSamples.WIDE) }
    CatalogSection("Elements without a card") { Sample(store, "plain", AgentViewSamples.LOOSE) }
    CatalogSection("Stopped") { Sample(store, "stopped", AgentViewSamples.BROKEN) }
    CatalogSection("Diagram · flowchart") { Diagram(DiagramSamples.FLOWCHART) }
    CatalogSection("Diagram · sequence") { Diagram(DiagramSamples.SEQUENCE) }
    CatalogSection("Diagram · while it streams") { Diagram(DiagramSamples.FLOWCHART, closed = false) }
    CatalogSection("Diagram · a kind not drawn") { Diagram(DiagramSamples.PIE) }
    val assets = LocalContext.current.assets
    val fixtures = remember(assets) {
        assets.list(FIXTURES).orEmpty().sorted().map { name -> name to assets.open("$FIXTURES/$name").bufferedReader().use { it.readText() } }
    }
    for ((name, source) in fixtures) {
        CatalogSection("Fixture · $name") { Sample(store, name, source) }
    }
}

@Composable
private fun Sample(store: ComponentStore, name: String, source: String) {
    Column {
        ComponentFenceCard(store, ComponentKey(PaneKey("catalog", "catalog"), name), source, onOpenLink = {}) {
            CodeBlock(MarkdownBlock.Code(ComponentFence.LANGUAGE, source))
        }
    }
}

/** A mermaid fence as a chat routes it: drawn when [DiagramFence.draws] and the library draws it, else code. */
@Composable
private fun Diagram(source: String, closed: Boolean = true) {
    val block = MarkdownBlock.Code("mermaid", source, closed)
    if (DiagramFence.draws(block)) {
        DiagramFenceCard(block) { CodeBlock(block) }
    } else {
        CodeBlock(block)
    }
}

/** Diagrams as an agent writes them; iOS's `DiagramSamples` holds the same, so the pictures compare. */
internal object DiagramSamples {
    const val FLOWCHART = """flowchart TD
  P[iPhone app] -->|prompt| R(Relay)
  R --> D{Desktop}
  D -->|diagram call| F[sheprd-fleet-ffi]
  F -->|SVG| P
  D --> T[Terminal]"""

    const val SEQUENCE = """sequenceDiagram
  participant Phone
  participant Computer
  participant Agent
  Phone->>Computer: Prompt with a screenshot
  Computer->>Agent: Prompt and picture path
  Agent-->>Computer: Answer with a diagram
  Computer-->>Phone: Transcript"""

    const val PIE = """pie title Time in CI
  "Tests" : 62
  "Build" : 30
  "Lint" : 8"""
}

/** Components as an agent writes them; the looks, [LOOSE], and [BROKEN] are iOS's `ComponentSamples`, so the pictures compare. */
internal object AgentViewSamples {
    val looks = listOf("card", "quiet", "tiles", "instrument")

    fun release(look: String): String = RELEASE.replace("LOOK", look)

    private const val RELEASE = """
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
    return ui.card { title = "Ready to merge", icon = "pull-request", look = "LOOK",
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

    const val CHARTS = """
local ui = require("@sheprd/ui")
return sheprd.mod { view = function()
  return ui.card { title = "This week", icon = "chart",
    ui.chart { label = "Minutes per job", unit = "min", points = {
      { label = "Lint", value = 4 }, { label = "Windows tests", value = 26, tone = "danger" }, { label = "iOS", value = 11.5 } } },
    ui.chart { kind = "column", label = "Merged", points = {
      { label = "Mon", value = 12 }, { label = "Tue", value = 7 }, { label = "Wed", value = 19, tone = "success" }, { label = "Thu", value = 3, tone = "warning" }, { label = "Fri", value = 9 } } },
    ui.chart { kind = "line", label = "Tests", points = {
      { label = "Mon", value = 218 }, { label = "Tue", value = 224 }, { label = "Wed", value = 312 }, { label = "Thu", value = 422 }, { label = "Fri", value = 414 } } },
    ui.diagram { source = "graph LR\n  phone --> relay --> desktop" },
    ui.code { text = "gh pr merge 2101 --merge\ngh pr merge 2124 --merge --delete-branch --body \"From the phone\"", language = "sh" },
  }
end }
"""

    const val WIDE = """
local ui = require("@sheprd/ui")
return sheprd.mod { view = function()
  return ui.card { title = "Runners",
    ui.table { columns = { "Host", "What it runs", "State", { title = "CPU", align = "end" }, { title = "Memory", align = "end" }, "Region", "Since", "Owner" }, rows = {
      { "m4-01", "Release builds for macOS and iOS", ui.badge { text = "Running", tone = "warning" }, "82%", "41 GB", "Paris", "09:12", "release" },
      { "m4-02", "Nightly screenshots", ui.badge { text = "Idle", tone = "success" }, "3%", "8 GB", "Paris", "11:40", "ci" },
    } } }
end }
"""

    const val LOOSE = """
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

    const val BROKEN = """
local ui = require("@sheprd/ui")
return sheprd.mod {
  view = function()
    return ui.text { text = missing.name }
  end,
}
"""

    /** A chat whose agent answers with one, for debug builds (`MainActivity.EXTRA_SAMPLE_CHAT`). */
    val chat: Transcript
        get() = Transcript(
            agent = "Claude Code",
            status = TranscriptStatus.Idle,
            entries = listOf(
                Entry(1, EntryKind.User("Which pull requests can go in today's release?")),
                Entry(2, EntryKind.Agent("Three are open. Pick the ones to take, and I'll merge them in order.")),
                Entry(3, EntryKind.Agent("```${ComponentFence.LANGUAGE}\n${release("card").trim()}\n```")),
            ),
        )
}
