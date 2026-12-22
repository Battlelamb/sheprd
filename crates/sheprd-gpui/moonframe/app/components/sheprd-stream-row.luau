-- One agent of the Settled Stream, laid out as the iOS and Android apps lay
-- out their agent rows: a rail in the status's color, the title on up to two
-- lines with its time, the latest reply (or the question it waits on) as a
-- preview, and a line of project › space · host with the pull request, the
-- status and its mark at the right edge. Lanes in a gutter on the left join agents that share a space.

type Lane = {
	color: string,
	-- The lane comes from a row above, goes on to a row below, and this row
	-- is one of its space's agents.
	up: boolean?,
	down: boolean?,
	dot: boolean?,
}

type Props = {
	title: string,
	preview: string?,
	project: string?,
	space: string?,
	host: string?,
	status: string?,
	pr: string?,
	pr_color: string?,
	time_label: string?,
	unread: boolean?,
	drafted: boolean?,
	selected: boolean?,
	title_lines: number?,
	preview_lines: number?,
	lanes: { Lane }?,
	theme: any,
}

local LANE = 9
-- Pinned text sizes and line height, so the list's row heights (the mod's
-- `36 + title_lines * 19 + preview_lines * 16`) hold whatever the app's
-- base font: a 14 px title line is 18.2 px, a 12 px line 15.6 px.
local TITLE = 14
local TEXT = 12
local LINE = 1.3

-- The status in words and its color: none for an idle agent read.
local function status_words(status: string?, unread: boolean, theme: any): (string, string?)
	local colors = theme.status or {}
	if status == "blocked" then
		return "Needs you", colors.blocked or theme.danger
	elseif status == "working" then
		return "Working", colors.working or theme.warning
	elseif status == "done" or unread then
		return "Done", colors.done or theme.success
	end
	return "Idle", nil
end

-- The status's mark, as the phones' StatusGlyph draws it: the turning orbit
-- while it works, a dot when it waits on the person or finished, a ring at
-- rest.
local function status_mark(status: string, color: string?, theme: any)
	if status == "working" then
		return ui.icon { "app-status-orbit", spin = true, size = TEXT, style = { color = color } }
	end
	return ui.row {
		width = 8,
		height = 8,
		shrink = false,
		style = {
			radius = 4,
			background = color,
			border = if color then nil else "all",
			border_color = if color then nil else theme.muted,
		},
	}
end

local function bar(color: string?, grow: boolean?, height: number?)
	return ui.row {
		width = 2,
		height = height,
		grow = grow,
		shrink = false,
		style = { background = color },
	}
end

-- One lane's piece of this row: a line from above, a dot, a line below.
local function lane_piece(lane: Lane)
	local up = if lane.up then lane.color else nil
	local down = if lane.down then lane.color else nil
	return ui.column {
		width = LANE,
		shrink = false,
		align = "center",
		gap = "none",
		bar(up, false, 9),
		if lane.dot then ui.row {
			width = 8,
			height = 8,
			shrink = false,
			style = { radius = 4, background = lane.color },
		} else bar(if lane.up and lane.down then lane.color else nil, false, 8),
		bar(down, true),
	}
end

return component {
	title = "Sheprd Stream Row",
	category = "Sheprd",
	icon = "message-square-text",
	description = "An agent row as the phone apps draw it: status rail, title and time, preview, and project › space · host with the pull request and, at the right, the status and its mark; optional lanes join agents of one space.",
	when = "In the Settled Stream's list, inside the clickable row.",
	props = {
		["title"] = "the agent's title (up to `title_lines`, 2)",
		["preview"] = "its latest reply, or the question it waits on (optional)",
		["project"] = "the project's name, first on the bottom line",
		["space"] = "the space (worktree or branch) after the project",
		["host"] = "the host, left out when hosts are hidden or grouped",
		["status"] = "\"blocked\", \"working\", \"done\" or \"idle\"",
		["pr"] = "the pull request's number, as a pill (optional)",
		["pr_color"] = "the pull request's color",
		["time_label"] = "\"now\", \"3m\", \"2h\"",
		["unread"] = "whether it has news the person has not read",
		["drafted"] = "whether its chat holds a draft not sent",
		["selected"] = "whether it is the agent shown",
		["lanes"] = "the gutter's lanes, each `{ color, up, down, dot }`",
		["theme"] = "`app.sheprd_theme`",
	},
	example = {
		title = "Direct connections on the same network",
		preview = "Should I go ahead with the separate LocalRoute type, or extend Route?",
		project = "sheprd",
		space = "feat/direct-lan-routes",
		host = "Local",
		status = "blocked",
		time_label = "2m",
		unread = true,
		lanes = { { color = "#3b82f6", down = true, dot = true } },
		theme = {},
	},

	build = function(props: Props)
		local theme = props.theme or {}
		local unread = props.unread == true
		local status = props.status or "idle"
		local words, color = status_words(status, unread, theme)
		local waiting = status == "blocked"
		-- An idle agent read has no rail but keeps its room, so titles align.
		local rail = if status == "idle" and not unread then nil else color
		local has_preview = type(props.preview) == "string" and props.preview ~= ""
		local danger = theme.danger or "#dc3545"
		local place = {
			if props.project then ui.text { props.project, size = TEXT, weight = "semibold", tone = "muted" } else false,
			if props.project and props.space then ui.text { "›", size = TEXT, tone = "muted" } else false,
		}
		local lanes = {}
		for _, lane in ipairs(props.lanes or {}) do
			table.insert(lanes, lane_piece(lane))
		end
		return ui.row {
			grow = true,
			align = "stretch",
			gap = "none",
			if #lanes > 0 then ui.row { shrink = false, gap = "none", align = "stretch", style = { padding = { left = 4 } }, table.unpack(lanes) } else false,
			ui.row {
				grow = true,
				align = "stretch",
				gap = "none",
				style = {
					margin = { x = 6, bottom = 4 },
					radius = 8,
					background = if props.selected then theme.active
						elseif waiting and #danger == 7 then `{danger}14`
						else nil,
				},
				ui.row { width = 3, shrink = false, style = { radius = 2, margin = { y = 4 }, background = rail } },
				ui.column {
					grow = true,
					style = { gap = 2, padding = { x = 8, y = 6 }, line_height = LINE },
					ui.row {
						align = "start",
						gap = "small",
						ui.row { grow = true, ui.text { props.title, size = TITLE, lines = props.title_lines or 2, weight = if unread then "semibold" else "medium" } },
						if props.drafted then ui.icon { name = "pencil", size = "small", tooltip = "Draft not sent", style = { color = theme.accent } } else false,
						if props.time_label then ui.text {
							props.time_label,
							size = TEXT,
							weight = if unread then "semibold" else "normal",
							style = { color = if unread then theme.accent else theme.muted },
						} else false,
					},
					if has_preview then ui.text {
						props.preview,
						size = TEXT,
						tone = if waiting or unread then nil else "muted",
						lines = props.preview_lines or 2,
					} else false,
					ui.row {
						align = "center",
						gap = "small",
						ui.row {
							grow = true,
							shrink = true,
							align = "center",
							gap = "small",
							place[1],
							place[2],
							if props.space then ui.row { shrink = true, ui.text { props.space, size = TEXT, tone = "muted", truncate = true } } else false,
							if props.host then ui.text { `· {props.host}`, size = TEXT, tone = "muted" } else false,
						},
						if props.pr then ui.row {
							shrink = false,
							style = { padding = { x = 6, y = 0 }, radius = 7, background = `{props.pr_color or theme.success or "#0d9488"}22` },
							ui.text { props.pr, size = TEXT, weight = "semibold", style = { color = props.pr_color or theme.success } },
						} else false,
						ui.row {
							class = "mf-stream-status",
							shrink = false,
							align = "center",
							style = { gap = 4 },
							status_mark(status, color, theme),
							ui.text {
								words,
								size = TEXT,
								weight = if color then "semibold" else "normal",
								tone = if color then nil else "muted",
								style = if color then { color = color } else nil,
							},
						},
					},
				},
			},
		}
	end,
}
