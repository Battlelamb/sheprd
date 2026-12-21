-- The Settled Stream's composer, pinned under the list: what to ask a new
-- agent, and in which project and on which host. Sending opens the New
-- worktree window filled in, where the agent and the rest are chosen.

type Choice = { id: string, label: string, detail: string? }

type Props = {
	prompt: string?,
	-- `app.sheprd`: its workspaces and devices give the projects and hosts.
	sheprd: any,
	-- The project picked, else the shown agent's, else the first.
	project: string?,
	focused_project: string?,
	-- The host picked, else the project's own.
	host: string?,
	-- "project" or "host" while that chip's menu is open.
	menu: string?,
	-- Whether a New worktree draft is open: sending then keeps the text,
	-- since the app raises that draft rather than replace it.
	draft_open: boolean?,
	theme: any,
}

type Target = { workspace: string, endpoint: string, linked: boolean }

-- Every project with an open Git checkout, each made from one of them (a
-- main checkout before a linked one), and the hosts listed. A checkout is
-- read once, by host and id, under the project id any of its rows gives:
-- the merged list's rows have one, a host's own rows may not. Closed
-- projects the sidebar keeps are left out: they have no form to open yet.
local function choices(sheprd: any): ({ Choice }, { [string]: Target }, { Choice })
	local checkouts, order = {}, {}
	local function read(ws: any, endpoint: string)
		if type(ws) ~= "table" or not ws.repo or not ws.id or ws.retained == true then return end
		local key = `{ws.endpoint or endpoint}/{ws.id}`
		local seen = checkouts[key]
		if seen then
			seen.project_id = seen.project_id or ws.project_id
			seen.project_name = seen.project_name or ws.project_name
			return
		end
		checkouts[key] = {
			id = ws.id, endpoint = ws.endpoint or endpoint, linked = ws.linked == true,
			project_id = ws.project_id, project_name = ws.project_name, repo_key = ws.repo_key, repo = ws.repo,
		}
		table.insert(order, key)
	end
	for _, ws in sheprd.workspaces or {} do
		read(ws, "local")
	end
	for _, dev in sheprd.devices or {} do
		for _, ws in dev.workspaces or {} do
			read(ws, dev.id or "local")
		end
	end
	local projects, targets = {}, {}
	for _, key in order do
		local ws = checkouts[key]
		local id = ws.project_id or ws.repo_key or ws.repo
		local best = targets[id]
		if not best then
			table.insert(projects, { id = id, label = ws.project_name or ws.repo })
		end
		if not best or (best.linked and not ws.linked) then
			targets[id] = { workspace = ws.id, endpoint = ws.endpoint, linked = ws.linked }
		end
	end
	local hosts = {}
	for _, dev in sheprd.devices or {} do
		if dev.id then table.insert(hosts, { id = dev.id, label = dev.label or dev.id }) end
	end
	table.sort(projects, function(a, b) return a.label < b.label end)
	return projects, targets, hosts
end

local function label_of(choices: { Choice }, id: string?): string?
	for _, choice in ipairs(choices) do
		if choice.id == id then return choice.label end
	end
	return nil
end

local function menu_row(choice: Choice, on: boolean, msg: any, theme: any)
	return ui.row {
		class = "mf-menu-row",
		align = "center",
		gap = "small",
		cursor = "pointer",
		msg = msg,
		style = { padding = { x = 8, y = 5 }, radius = 6, background = if on then theme.active else nil },
		ui.row { width = 12, shrink = false, if on then ui.icon { "check", size = "small", style = { color = theme.accent } } else false },
		ui.row { grow = true, ui.text { choice.label, truncate = true } },
		if choice.detail then ui.text { choice.detail, size = "small", tone = "muted" } else false,
	}
end

-- A chip naming the choice, its menu above it while open.
local function chip(kind: string, icon: string, text: string, choices: { Choice }, picked: string?, props: Props)
	local theme = props.theme or {}
	local open = props.menu == kind and #choices > 1
	local rows = {}
	if open then
		for _, choice in ipairs(choices) do
			local msg = if kind == "project" then { pick_project = choice.id } else { pick_host = choice.id }
			table.insert(rows, menu_row(choice, choice.id == picked, msg, theme))
		end
	end
	return ui.popover {
		open = open,
		dismiss = { close_composer_menu = true },
		side = "top",
		align = "start",
		gap = 4,
		width = 240,
		keys = { escape = { close_composer_menu = true } },
		content = ui.column {
			gap = "none",
			scroll = "y",
			max_height = 320,
			style = { padding = { x = 4, y = 4 }, radius = 9, background = theme.surface, border = "all", border_color = theme.active },
			table.unpack(rows),
		},
		ui.row {
			class = "mf-chip",
			align = "center",
			gap = "small",
			shrink = false,
			cursor = if #choices > 1 then "pointer" else nil,
			msg = if #choices > 1 then { composer_menu = kind } else nil,
			tooltip = if kind == "project" then "Project for the new agent" else "Host it runs on",
			style = {
				padding = { x = 7, y = 3 },
				radius = 7,
				background = if open then theme.active else theme.surface,
				border = "all",
				border_color = theme.active,
			},
			ui.icon { icon, size = "small", tone = "muted" },
			ui.text { text, size = "small", truncate = true },
			if #choices > 1 then ui.icon { "chevron-up", size = "small", tone = "muted" } else false,
		},
	}
end

return component {
	title = "Sheprd Stream Composer",
	category = "Sheprd",
	icon = "message-square-plus",
	description = "Asks a new agent from under the agent list: a prompt, the project and the host; sending opens the New worktree window filled in.",
	when = "At the bottom of the Settled Stream.",
	props = {
		["prompt"] = "what was typed",
		["sheprd"] = "`app.sheprd`, for its projects and hosts",
		["project"] = "the project picked, by id",
		["focused_project"] = "the shown agent's project, the default",
		["host"] = "the host picked, by endpoint id",
		["menu"] = "\"project\" or \"host\" while its menu is open",
		["theme"] = "`app.sheprd_theme`",
	},
	example = {
		prompt = "",
		sheprd = {
			workspaces = { { id = "w1", repo = "sheprd", project_name = "sheprd" } },
			devices = { { id = "local", label = "Local" }, { id = "ssh:studio", label = "studio" } },
		},
		theme = {},
	},

	build = function(props: Props)
		local theme = props.theme or {}
		local projects, targets, hosts = choices(props.sheprd or {})
		local picked = if props.project and targets[props.project] then props.project
			elseif props.focused_project and targets[props.focused_project] then props.focused_project
			else (projects[1] and projects[1].id)
		local target = picked and targets[picked]
		local host_id = props.host or (target and target.endpoint)
		local project = label_of(projects, picked)
		local host = label_of(hosts, host_id)
		local ready = target ~= nil
		local send = if target then { start_new = { workspace = target.workspace, endpoint = target.endpoint, host = host_id, keep = props.draft_open == true or nil } } else nil
		return ui.column {
			shrink = false,
			gap = "small",
			style = {
				margin = { x = 8, bottom = 6 },
				padding = { x = 8, y = 7 },
				radius = 10,
				background = theme.surface,
				border = "all",
				border_color = if props.menu then theme.accent else theme.active,
			},
			ui.input {
				id = "settled-composer",
				value = props.prompt or "",
				placeholder = if project then `Ask a new agent in {project}…` else "Open a project to start agents here",
				multiline = true,
				rows = 1,
				max_rows = 6,
				enter = "submit",
				change = { prompt_edit = true },
				submit = send,
			},
			ui.row {
				align = "center",
				gap = "small",
				if project then chip("project", "folder", project, projects, picked, props) else false,
				if host then chip("host", "server", host, hosts, host_id, props) else false,
				ui.spacer(),
				ui.row {
					shrink = false,
					align = "center",
					justify = "center",
					width = 24,
					height = 24,
					cursor = if ready then "pointer" else nil,
					msg = send,
					tooltip = "Open New worktree with this prompt",
					style = { radius = 12, background = if ready then theme.accent else theme.active },
					ui.icon { "arrow-up", size = "small", style = { color = if ready then theme.on_accent else theme.muted } },
				},
			},
		}
	end,
}
