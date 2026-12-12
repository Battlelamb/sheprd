-- Every element once, with its less usual props.
local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { tab = "Runs", how = "Merge", count = 2, note = "", on = false } end,
  update = function(state, msg)
    if msg == "send" then
      return state, { sheprd.send("Merged " .. state.count, { how = state.how, note = state.note }) }
    elseif msg == "later" then
      return state, { sheprd.timer(2, "toggle") }
    elseif msg == "toggle" then
      state.on = not state.on
    else
      state[msg.id] = msg.value
    end
  end,
  view = function(state)
    return ui.card { title = "Nightly", icon = "chart", look = "tiles",
      ui.row { gap = "small", align = "center",
        ui.metric { value = 12, label = "passed", tone = "success" },
        ui.metric { value = "3.5 min", label = "median" } },
      ui.tabs { id = "tab", value = state.tab, options = { "Runs", "Flow" } },
      ui.table {
        columns = { "Run", { title = "Time", align = "end", width = 0.5 } },
        rows = {
          { "main", "4 min", msg = { run = 1 }, selected = state.on },
          { ui.badge { text = "Failed", tone = "danger" }, ui.text { text = "9 min", tone = "muted", size = "small" } },
        },
      },
      ui.chart { label = "Minutes", unit = "min", points = { { label = "Mon", value = 4 }, { label = "Tue", value = 9, tone = "danger" } } },
      ui.chart { kind = "line", points = { { label = "Mon", value = 1.5 }, { label = "Tue", value = 0 } } },
      ui.diagram { source = "graph LR\n  a --> b" },
      ui.code { text = "just ci", language = "sh" },
      ui.list { "First", ui.text { text = "Second", weight = "bold", strike = true, truncate = true } },
      ui.divider {},
      ui.column { gap = "none", msg = "toggle",
        ui.progress { value = 0.5 }, ui.progress {}, ui.meter { value = 0.9, label = "Disk", tone = "warning" },
        ui.toggle { label = "Notify", on = state.on, msg = "toggle" },
        ui.slider { id = "count", label = "Parallel", value = state.count, min = 1, max = 4 } },
      ui.row { ui.icon { name = "shield", tone = "attention" }, ui.link { label = "Docs", url = "https://sheprd.org/docs" },
        ui.spacer {}, ui.tooltip { text = "Why", ui.icon { name = "issue" } } },
      footer = {
        ui.input { id = "note", value = state.note, placeholder = "Add a note" },
        ui.select { id = "how", value = state.how, options = { "Merge", "Squash" } },
        ui.button { label = "Merge", msg = "send", tone = "accent", filled = true },
        ui.button { name = "more", msg = "later", aria_label = "Later" },
      },
    }
  end,
}
