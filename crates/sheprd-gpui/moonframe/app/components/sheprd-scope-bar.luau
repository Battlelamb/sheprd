-- The 3-Pane agent list's bar under its search: Recent / Priority /
-- Workspace, and the pill naming the host, project or worktree picked in
-- Spaces, with × All to show every agent again.

type Props = {
	sort: string,
	scope: any,
	clear_seq: number?,
	theme: any,
}

return component {
	title = "Sheprd Scope Bar",
	category = "Sheprd",
	icon = "list-filter",
	description = "The 3-Pane agent list's sort pills and the scope picked in Spaces.",
	when = "Under the search of the 3-Pane agent list.",
	props = {
		["sort"] = "\"recent\", \"priority\" or \"workspace\"",
		["scope"] = "the host, project or worktree picked, or nil",
		["clear_seq"] = "the pick's sequence, sent back by × All",
		["theme"] = "`app.sheprd_theme`",
	},
	example = { sort = "recent", theme = {} },

	build = function(props: Props)
		local theme = props.theme or {}
		local sort_mode = props.sort
		local scope = props.scope
		local pick_seq = props.clear_seq or 0
		local function sort_pill(id: string, lbl: string)
			local on = sort_mode == id
			return ui.row {
				shrink = false,
				msg = { set_sort = id },
				style = {
					padding = { x = 8, y = 3 },
					radius = 6,
					background = if on then theme.active else nil,
					border = if on then "all" else nil,
					border_color = if on then theme.active else nil,
				},
				ui.text {
					lbl,
					size = "small",
					weight = if on then "semibold" else "normal",
					tone = if on then nil else "muted",
				},
			}
		end

		return ui.column {
			gap = "none",
			shrink = false,
			style = { border = "bottom", border_color = theme.active },
			ui.row {
				align = "center",
				gap = "none",
				shrink = false,
				style = { gap = 2, padding = { x = 8, bottom = 6 } },
				sort_pill("recent", "Recent"),
				sort_pill("priority", "Priority"),
				sort_pill("workspace", "Workspace"),
			},
			if scope then ui.row {
				align = "center",
				gap = "small",
				shrink = false,
				style = { padding = { x = 10, bottom = 7 } },
				ui.row {
					shrink = false,
					style = { padding = { x = 6, y = 2 }, radius = 5, background = theme.accent },
					ui.text {
						if scope.kind == "host" then "HOST"
							elseif scope.kind == "project" then "PROJECT"
							elseif scope.is_main then "MAIN"
							else "WORKTREE",
						size = "small",
						weight = "bold",
						style = { color = theme.on_accent },
					},
				},
				ui.row {
					grow = true,
					ui.text { scope.label or "Filtered", size = "small", weight = "semibold", truncate = true },
				},
				ui.row {
					shrink = false,
					msg = { clear_scope = true, clear_seq = pick_seq },
					tooltip = "Show all agents",
					style = {
						padding = { x = 6, y = 2 },
						radius = 5,
						border = "all",
						border_color = theme.active,
						background = theme.surface,
					},
					ui.text { "× All", size = "small", tone = "muted" },
				},
			} else false,
		}
	end,
}
