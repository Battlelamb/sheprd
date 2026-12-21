-- A settled agent: one quiet line under the list's Settled header, with a
-- dot (or its repository's tile), the title, and the host or the agent.

type Props = {
	title: string,
	focused: boolean?,
	trailing: string?,
	-- The repository tile's color, shown instead of the plain dot.
	tile: string?,
	msg: any,
	-- Sent on a right-click: the window's own agent menu, when given.
	context: any,
	theme: any,
}

return component {
	title = "Sheprd Settled Row",
	category = "Sheprd",
	icon = "check",
	description = "A settled agent's line: a dot or repository tile, the title, and the host or agent.",
	when = "Under the Settled header of the Settled Stream and the 3-Pane agent list.",
	props = {
		["title"] = "the agent's title",
		["focused"] = "whether it is the agent shown",
		["trailing"] = "the host or agent name, quiet on the right",
		["tile"] = "the repository tile's color (optional)",
		["msg"] = "sent on a click",
		["context"] = "sent on a right-click (optional)",
		["theme"] = "`app.sheprd_theme`",
	},
	example = { title = "Commit and open a PR", trailing = "Local", theme = {} },

	build = function(props: Props)
		local theme = props.theme or {}
		local focused = props.focused == true
		return ui.row {
			class = "mf-settled-row",
			align = "center",
			gap = "small",
			shrink = false,
			msg = props.msg,
			context = props.context,
			style = { padding = { x = 8, y = 5 }, radius = 7, background = if focused then theme.active else nil },
			if props.tile then ui.row { width = 6, height = 6, shrink = false, style = { radius = 2, background = props.tile } }
				elseif props.context == nil then ui.row { width = 6, height = 6, shrink = false, style = { radius = 3, background = theme.muted, opacity = 0.45 } }
				else false,
			ui.row { grow = true, ui.text { props.title, size = "small", tone = if focused then nil else "muted", weight = if focused then "semibold" else nil, truncate = true } },
			if props.trailing then ui.text { props.trailing, size = "small", tone = "muted", style = { opacity = if props.context == nil then 0.65 else nil } } else false,
		}
	end,
}
