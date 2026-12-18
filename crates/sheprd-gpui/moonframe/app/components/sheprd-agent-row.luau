-- The inside of an agent card, laid out as the Android app lays out its
-- agent rows: the title with its time, the latest reply as a preview, and a
-- quiet footer of worktree · host, the pull request, and the status in words.

type Props = {
	title: string,
	preview: string?,
	place: string?,
	pr: string?,
	pr_color: string?,
	status: string?,
	state: string?,
	time_label: string?,
	unread: boolean?,
	drafted: boolean?,
	title_lines: number?,
	preview_lines: number?,
	theme: any,
}

-- How long ago `label` ("now", "3m", "2h") was, in words.
local function ago(label: string?): string?
	if type(label) ~= "string" or label == "" then return nil end
	if label == "now" then return "just now" end
	return `{label} ago`
end

-- The footer's status words and their color, as Android's status line
-- reads them: none for an idle agent with nothing unread. The third value
-- tells whether the words carry the time, so the title need not.
local function status_line(props: Props, theme: any): (string?, string?, boolean)
	local colors = theme.status or {}
	local st = props.status or "idle"
	if st == "blocked" then
		return "Needs you", colors.blocked or theme.danger, false
	elseif st == "working" then
		local words = if type(props.state) == "string" and props.state ~= "" then props.state else "Working"
		if props.time_label then words = `{words} · {props.time_label}` end
		return words, colors.working or theme.warning, props.time_label ~= nil
	elseif st == "done" or props.unread then
		local when = ago(props.time_label)
		return if when then `Finished {when}` else "Finished", colors.done or theme.success, when ~= nil
	end
	return nil, nil, false
end

return component {
	title = "Sheprd Agent Row",
	category = "Sheprd",
	icon = "message-square-text",
	description = "The inside of an agent card as the Android app draws it: title and time, a preview of the latest reply, and a footer of worktree · host, the pull request, and the status in words.",
	when = "As the child of a `sheprd-agent-card` in an agent list.",
	props = {
		["title"] = "the agent's title",
		["preview"] = "its latest reply or what it is doing (optional)",
		["place"] = "worktree · host, quiet in the footer (optional)",
		["pr"] = "the pull request's number, as a pill (optional)",
		["pr_color"] = "the pull request's color",
		["status"] = "\"blocked\", \"working\", \"done\" or \"idle\"",
		["state"] = "what a working agent says it is doing (optional)",
		["time_label"] = "\"now\", \"3m\", \"2h\": since its last turn, or a working turn's length",
		["unread"] = "whether it has news the person has not read",
		["drafted"] = "whether its chat holds a draft not sent",
		["title_lines"] = "lines the title may wrap to (1)",
		["preview_lines"] = "lines the preview may wrap to (2)",
		["theme"] = "`app.sheprd_theme`",
	},
	example = {
		title = "Continue all three tracks",
		preview = "All three tracks completed. We found a real GPUI bug.",
		place = "v2 moonframe · m4max",
		pr = "#440",
		status = "done",
		time_label = "3m",
		unread = true,
		theme = {},
	},

	build = function(props: Props)
		local theme = props.theme or {}
		local unread = props.unread == true
		local words, color, tells_time = status_line(props, theme)
		-- The time sits by the title only when the status line does not tell it.
		local clock = if tells_time then nil else props.time_label
		local has_preview = type(props.preview) == "string" and props.preview ~= ""
		local has_place = type(props.place) == "string" and props.place ~= ""
		return ui.column {
			grow = true,
			style = { gap = 2 },
			ui.row {
				align = "start",
				gap = "small",
				ui.row { grow = true, ui.text { props.title, lines = props.title_lines or 1, weight = if unread then "semibold" else "medium" } },
				if props.drafted then ui.icon { name = "pencil", size = "small", tooltip = "Draft not sent", style = { color = theme.accent } } else false,
				if clock then ui.text {
					clock,
					size = "small",
					weight = if unread then "semibold" else "normal",
					style = { color = if unread then theme.accent else theme.muted },
				} else false,
			},
			if has_preview then ui.text {
				props.preview,
				size = "small",
				tone = if unread then nil else "muted",
				lines = props.preview_lines or 2,
			} else false,
			if has_place or props.pr or words then ui.row {
				align = "center",
				gap = "small",
				ui.row { grow = true, if has_place then ui.text { props.place, size = "small", tone = "muted", truncate = true } else false },
				if props.pr then ui.row {
					shrink = false,
					style = { padding = { x = 6, y = 0 }, radius = 7, background = `{props.pr_color or theme.success or "#0d9488"}22` },
					ui.text { props.pr, size = "small", weight = "semibold", style = { color = props.pr_color or theme.success } },
				} else false,
				if words then ui.row {
					align = "center",
					gap = "small",
					shrink = false,
					ui.row { width = 6, height = 6, shrink = false, style = { radius = 3, background = color } },
					ui.text { words, size = "small", weight = "medium", style = { color = color } },
				} else false,
			} else false,
		}
	end,
}
