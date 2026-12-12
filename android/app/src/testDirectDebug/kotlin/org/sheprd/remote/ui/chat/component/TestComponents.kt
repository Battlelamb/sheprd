package org.sheprd.remote.ui.chat.component

/** Components with more to tap than the catalog's. */
internal object TestComponents {
    /** A count, a filter, and a button that is off when nothing is picked. */
    const val MERGE = """
local ui = require("@sheprd/ui")
local prs = {
  { "#2101", "Issues: assigned-to-me scope", "Passed", "success", "11 min" },
  { "#2124", "Answer vault requests from the phone's lock screen", "Passed", "success", "18 min" },
  { "#2157", "Windows: install the update on quit", "Failed", "danger", "26 min" },
  { "#2194", "iOS deploy server sheet", "Running", "warning", "7 min" },
}
return sheprd.mod {
  init = function() return { picked = { true, true, false, false }, show = "All", how = "Merge", note = "" } end,
  update = function(state, msg)
    if msg == "go" then
      return state, { sheprd.send(state.how .. " the picked pull requests", { how = state.how, note = state.note }) }
    elseif type(msg) == "number" then
      state.picked[msg] = not state.picked[msg]
    else
      state[msg.id] = msg.value
    end
  end,
  view = function(state)
    local rows, count = {}, 0
    for index, pr in prs do
      if state.picked[index] then count += 1 end
      if state.show == "All" or pr[3] == state.show then
        table.insert(rows, { pr[1], pr[2], ui.badge { text = pr[3], tone = pr[4] }, pr[5],
          msg = index, selected = state.picked[index] })
      end
    end
    return ui.card { title = "Ready to merge", icon = "pull-request", look = "card",
      ui.row { gap = "small",
        ui.metric { value = 4, label = "open" },
        ui.metric { value = 2, label = "passed", tone = "success" },
        ui.metric { value = 1, label = "failed", tone = "danger" } },
      ui.tabs { id = "show", value = state.show, options = { "All", "Passed", "Failed" } },
      ui.table { rows = rows, columns = { { title = "PR", width = 0.5 }, { title = "Title", width = 2 }, "CI", { title = "Time", align = "end", width = 0.5 } } },
      footer = {
        ui.input { id = "note", value = state.note, placeholder = "Add a note for the agent" },
        ui.select { id = "how", value = state.how, options = { "Merge", "Squash", "Rebase" } },
        ui.button { label = "Merge " .. count, msg = "go", tone = "accent", filled = true, disabled = count == 0 },
      },
    }
  end,
}
"""

    /** Controls outside a card. */
    const val PLAIN = """
local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { count = 2, on = true, name = "" } end,
  update = function(state, msg)
    if msg == "toggle" then state.on = not state.on elseif type(msg) == "table" then state[msg.id] = msg.value end
  end,
  view = function(state)
    return ui.column { gap = "normal",
      ui.row { align = "center", ui.icon { name = "shield", tone = "attention" }, ui.text { text = "Nightly build, with a name long enough to wrap", weight = "bold" }, ui.spacer {}, ui.badge { text = "Held", tone = "warning" } },
      ui.input { id = "name", label = "Branch", value = state.name, placeholder = "main" },
      ui.slider { id = "count", label = "Jobs at once", value = state.count, min = 1, max = 8 },
      ui.toggle { label = "Notify when it ends", on = state.on, msg = "toggle" },
      ui.meter { value = 0.7, label = "Disk", tone = "warning" },
      ui.row { gap = "small", ui.button { label = "Start", msg = 1, tone = "success", filled = true }, ui.button { label = "Skip tonight", msg = 2 }, ui.button { label = "Cancel the run", msg = 3, tone = "danger" }, ui.button { name = "refresh", msg = 4, aria_label = "Refresh" } },
      ui.link { label = "Read the docs", url = "https://sheprd.org/docs" },
    }
  end,
}
"""
}
