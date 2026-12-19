-- A pure view. Build the four layouts once. Braced slots bind to each
-- agent at display time, so a new answer never invalidates the layout.
local function agent(kind, unread)
	return ui.link {
		key = kind .. (if unread then "-unread" else "-read"),
		route = { agent = "{id}" },
		ui.text { "{title}", key = "title", style = { weight = if unread then "bold" else "regular" } },
		ui.row {
			key = "preview",
			ui.icon { if kind == "terminal" then "apple.terminal" else "{symbol}" },
			ui.text { "{detail}", style = { color = if unread then "primary" else "secondary" } },
		},
		ui.row {
			key = "footer",
			-- Empty slots disappear. The label repeats for every tag.
			ui.text { "{workspace}", key = "workspace" },
			ui.text { "{agent}", key = "agent" },
			ui.badge { "{pull}", key = "pull" },
			ui.badge { "{label}", key = "label" },
		},
	}
end

return mod {
	view = function()
		return ui.list {
			ui.section {
				header = ui.row { ui.text { "{title}" }, ui.text { "{count}", digits = true } },
				agent("chat", false),
				agent("chat", true),
				agent("terminal", false),
				agent("terminal", true),
			},
		}
	end,
}
