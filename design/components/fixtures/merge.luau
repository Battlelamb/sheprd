local ui = require("@sheprd/ui")
local prs = {
  { number = "#12", title = "Faster sync", ok = true },
  { number = "#15", title = "New login", ok = false },
}
return sheprd.mod {
  init = function() return { picked = { [1] = true }, how = "Merge", note = "" } end,
  update = function(state, msg)
    if msg == "go" then
      local chosen = {}
      for index, pr in prs do
        if state.picked[index] then table.insert(chosen, pr.number) end
      end
      return state, { sheprd.send(state.how .. " " .. table.concat(chosen, ", "),
        { pull_requests = chosen, how = state.how, note = state.note }) }
    elseif type(msg) == "number" then
      state.picked[msg] = not state.picked[msg]
    else
      state[msg.id] = msg.value
    end
    return state
  end,
  view = function(state)
    local rows = {}
    for index, pr in prs do
      rows[index] = { pr.number, pr.title,
        ui.badge { text = pr.ok and "Passed" or "Failed", tone = pr.ok and "success" or "danger" },
        msg = index, selected = state.picked[index] == true }
    end
    return ui.card { title = "Ready to merge", icon = "pull-request",
      ui.table { columns = { { title = "PR", width = 0.4 }, { title = "Title", width = 2 }, "CI" }, rows = rows },
      footer = {
        ui.input { id = "note", value = state.note, placeholder = "Add a note" },
        ui.select { id = "how", value = state.how, options = { "Merge", "Squash" } },
        ui.button { label = "Use these", msg = "go", tone = "accent", filled = true },
      },
    }
  end,
}
