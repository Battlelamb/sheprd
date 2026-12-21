-- An agent row with the Settled Stream's right-click menu: Settle (or Move
-- to Active for a settled one), Show in Spaces, Open Agent, Agent Actions.
-- Each pick goes to the drawing mod as `{ menu_pick = id }`.

type Props = {
	open: boolean?,
	settled: boolean?,
	-- Sent on a right-click, to open this menu.
	context: any,
	theme: any,
	[number]: any,
}

local ACTIVE_MENU_ITEMS = {
	{ id = "settle", label = "Settle", icon = "check" },
	{ id = "reveal", label = "Show in Spaces", icon = "folder" },
	{ id = "open", label = "Open Agent", icon = "external-link" },
	"separator",
	{ id = "pane_menu", label = "Agent Actions…", icon = "ellipsis" },
}

local SETTLED_MENU_ITEMS = {
	{ id = "wake", label = "Move to Active", icon = "arrow-up" },
	{ id = "reveal", label = "Show in Spaces", icon = "folder" },
	{ id = "open", label = "Open Agent", icon = "external-link" },
	"separator",
	{ id = "pane_menu", label = "Agent Actions…", icon = "ellipsis" },
}

local function card_context_menu(open: boolean, theme, ctx, items, child)
	-- Fast path: skip building the popover and menu items until right-clicked
	-- so scrolling never allocates hundreds of closed menu nodes.
	if not open then
		return ui.column { grow = true, gap = "none", context = ctx, child }
	end
	local rows = {}
	for _, entry in ipairs(items) do
		if entry == "separator" then
			table.insert(rows, ui.row { height = 1, shrink = false, style = { background = theme.active, margin = { y = 3 } } })
		else
			table.insert(rows, ui.row {
				align = "center", gap = "small", shrink = false,
				msg = { menu_pick = entry.id },
				style = { padding = { x = 8, y = 5 }, radius = 6 },
				if entry.icon then ui.icon { entry.icon, size = "small", tone = "muted" } else false,
				ui.text { entry.label, size = "small", truncate = true },
			})
		end
	end
	return ui.popover {
		open = true,
		dismiss = { close_menu = true },
		side = "bottom",
		align = "end",
		gap = 4,
		width = 186,
		keys = { escape = { close_menu = true } },
		content = ui.column {
			gap = "none",
			style = { padding = { x = 4, y = 4 }, radius = 9, background = theme.surface, border = "all", border_color = theme.active },
			table.unpack(rows),
		},
		ui.column { grow = true, gap = "none", context = ctx, child },
	}
end

return component {
	title = "Sheprd Agent Menu",
	category = "Sheprd",
	icon = "ellipsis",
	description = "Wraps an agent row with its right-click menu: Settle or Move to Active, Show in Spaces, Open Agent, Agent Actions.",
	when = "Around each agent row of the Settled Stream and the 3-Pane agent list.",
	props = {
		["open"] = "whether the menu shows",
		["settled"] = "whether the agent is settled, which offers Move to Active",
		["context"] = "the message a right-click sends",
		["theme"] = "`app.sheprd_theme`",
	},
	example = { open = false, theme = {}, ui.text { "Fix failing tests" } },

	build = function(props: Props)
		local items = if props.settled then SETTLED_MENU_ITEMS else ACTIVE_MENU_ITEMS
		return card_context_menu(props.open == true, props.theme or {}, props.context, items, props[1])
	end,
}
