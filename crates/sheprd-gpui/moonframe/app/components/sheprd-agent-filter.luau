-- The agent list's filter, as the phone apps have it: one button beside the
-- search field, marked when something is filtered, opening a menu to show
-- every agent again, only unread ones, one host's, or one project's.

type Choice = { id: string, label: string, count: number? }

type Props = {
	hosts: { Choice }?,
	host: string?,
	projects: { Choice }?,
	project: string?,
	unread_only: boolean?,
	unread: number?,
	open: boolean?,
	theme: any,
}

local function menu_row(icon: string?, label: string, count: number?, on: boolean, msg: any, theme: any)
	return ui.row {
		align = "center",
		gap = "small",
		shrink = false,
		cursor = "pointer",
		msg = msg,
		style = { padding = { x = 8, y = 5 }, radius = 6, background = if on then theme.active else nil },
		if icon then ui.icon { icon, size = "small", tone = "muted" } else false,
		ui.row { grow = true, ui.text { label, size = "small", weight = if on then "semibold" else nil, truncate = true } },
		if count then ui.text { tostring(count), size = "small", tone = "muted" } else false,
		ui.row {
			width = 12,
			shrink = false,
			if on then ui.icon { "check", size = "small", style = { color = theme.accent } } else false,
		},
	}
end

local function divider(theme: any)
	return ui.row { height = 1, shrink = false, style = { background = theme.active, margin = { y = 3 } } }
end

local function heading(text: string)
	return ui.row {
		shrink = false,
		style = { padding = { x = 8, top = 4, bottom = 2 } },
		ui.text { text, size = "small", weight = "semibold", tone = "muted" },
	}
end

return component {
	title = "Sheprd Agent Filter",
	category = "Sheprd",
	icon = "list-filter",
	description = "A filter button for an agent list, as on the phones: marked while something is filtered, opening a menu of Show All Agents, Unread Only, the hosts, and the projects, each with its agent count.",
	when = "Beside the search field of an agent list, in place of rows of filter chips.",
	props = {
		["hosts"] = "the hosts to pick from: `{ id, label, count }`; shown when more than one",
		["host"] = "the picked host's id, or \"all\"",
		["projects"] = "the projects to pick from: `{ id, label, count }`, busiest first",
		["project"] = "the picked project's id, or \"all\"",
		["unread_only"] = "whether only unread and blocked agents show",
		["unread"] = "how many agents are unread or blocked",
		["open"] = "whether the menu is open",
		["theme"] = "`app.sheprd_theme`, for the colors",
	},
	example = {
		hosts = { { id = "local", label = "Local", count = 3 }, { id = "ssh:m4max", label = "m4max", count = 2 } },
		projects = { { id = "sheprd", label = "sheprd", count = 4 }, { id = "moonframe", label = "moonframe", count = 1 } },
		host = "all",
		project = "sheprd",
		theme = {},
	},

	build = function(props: Props)
		local theme = props.theme or {}
		local host = props.host or "all"
		local project = props.project or "all"
		local filtered = host ~= "all" or project ~= "all" or props.unread_only == true
		local unread = props.unread or 0
		-- The menu's rows only while it is open, so a closed menu costs nothing.
		local rows = {}
		if props.open == true then
			rows = {
				menu_row("x", "Show All Agents", nil, false, { clear_filters = true }, theme),
				menu_row("message-square-dot", if unread > 0 then `Unread Only ({unread})` else "Unread Only", nil, props.unread_only == true, { toggle_unread = true }, theme),
			}
			local hosts = props.hosts or {}
			if #hosts > 1 then
				table.insert(rows, divider(theme))
				table.insert(rows, heading("Hosts"))
				for _, choice in ipairs(hosts) do
					local on = choice.id == host
					table.insert(rows, menu_row("server", choice.label, choice.count, on, { set_host = if on then "all" else choice.id }, theme))
				end
			end
			local projects = props.projects or {}
			if #projects > 0 then
				table.insert(rows, divider(theme))
				table.insert(rows, heading("Projects"))
				for _, choice in ipairs(projects) do
					local on = choice.id == project
					table.insert(rows, menu_row("folder", choice.label, choice.count, on, { project = if on then "all" else choice.id }, theme))
				end
			end
		end
		local ink = if filtered then theme.accent else theme.muted
		return ui.popover {
			open = props.open == true,
			dismiss = { close_filter_menu = true },
			side = "bottom",
			align = "end",
			gap = 4,
			width = 230,
			keys = { escape = { close_filter_menu = true } },
			content = ui.column {
				gap = "none",
				scroll = "y",
				max_height = 420,
				style = { padding = { x = 4, y = 4 }, radius = 9, background = theme.surface, border = "all", border_color = theme.active },
				table.unpack(rows),
			},
			ui.row {
				class = "mf-chip",
				align = "center",
				shrink = false,
				cursor = "pointer",
				msg = { toggle_filter_menu = true },
				tooltip = if filtered then "Filter agents (active)" else "Filter agents",
				style = {
					padding = { x = 6, y = 5 },
					radius = 7,
					border = "all",
					border_color = if filtered then theme.accent else theme.active,
					background = theme.surface,
				},
				ui.icon { "list-filter", size = "small", style = { color = ink } },
				if filtered then ui.row {
					width = 6, height = 6, shrink = false,
					float = { top = -3, right = -3 },
					style = { radius = 3, background = theme.accent },
				} else false,
			},
		}
	end,
}
