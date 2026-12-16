-- Like Studio, keep snapshots out of persisted mod state. The token routes
-- publications, while Moondata checks the sender and the connector fingerprint.
local window = string.format("%08x%08x%08x", math.random(0, 0x3fffffff), math.random(0, 0x3fffffff), math.random(0, 0x3fffffff))
local provider = "provider:sheprd_data"
local snapshot = nil

local function connector()
	return snapshot and snapshot.packages and snapshot.packages.github
end

local function selectSource(state, read, refresh)
	state.pending = read
	return state, { { to = provider, msg = {
		window = window, sources = if read then { "github" } else {}, refresh = refresh,
	} } }
end

local function caption(text)
	return ui.text { text, size = "small", tone = "muted" }
end

local function dot(color)
	return ui.row { width = 8, height = 8, shrink = false, style = { background = color, radius = 4 } }
end

-- Each arc is proportional to the count in its legend row. Limit the gap
-- to a fraction of the arc so a lone agent is still visible on a busy host.
local function ring(groups, total)
	local paths, start = {}, -math.pi / 2
	for _, group in groups do
		if group.count == 0 then continue end
		local sweep = 2 * math.pi * group.count / total
		local gap = if group.count == total then 0 else math.min(0.055, sweep / 4)
		local steps = math.ceil(sweep * 14)
		local points = {}
		for i = 0, steps do
			local angle = start + gap / 2 + (sweep - gap) * i / steps
			table.insert(points, 56 + 50 * math.cos(angle))
			table.insert(points, 56 + 50 * math.sin(angle))
		end
		table.insert(paths, { points = points, color = group.color, stroke = 8 })
		start += sweep
	end
	return ui.column {
		width = 112, height = 112, shrink = false,
		ui.paths { width = 112, height = 112, paths = paths },
		ui.column {
			float = "fill", align = "center", justify = "center", gap = "none",
			ui.text { tostring(total), weight = "bold", style = { font_size = 30 } },
			caption(if total == 1 then "Agent" else "Agents"),
		},
	}
end

local function overview(agents, waiting, theme)
	local groups = {
		{ label = "Working", color = theme.accent or "accent", count = 0 },
		{ label = "Needs you", color = theme.warning or "warning", count = #waiting },
		{ label = "Done", color = theme.success or "success", count = 0 },
		{ label = "Idle", color = theme.muted or "muted-foreground", count = 0 },
		{ label = "Unknown", color = theme.subtext or "muted-foreground", count = 0, optional = true },
	}
	local index = { working = 1, done = 3, idle = 4 }
	for _, agent in agents do
		if agent.status ~= "blocked" then
			groups[index[agent.status] or 5].count += 1
		end
	end
	local legend = ui.column { grow = true, style = { gap = 9 } }
	for _, group in groups do
		if group.count == 0 and group.optional then continue end
		table.insert(legend, ui.row {
			align = "center", style = { gap = 9 },
			dot(group.color), ui.text { group.label }, ui.spacer(),
			ui.text { tostring(group.count), weight = "bold", style = { font_size = 15 } },
		})
	end
	return ui.row {
		class = "dashboard-overview", align = "center", shrink = false,
		ring(groups, #agents), legend,
	}
end

local function reviewAlert()
	local item = connector()
	local result = item and item.allowed and snapshot.results.github
	if not result or result.error or result.updating then return nil end
	for _, row in result.rows or {} do
		if (row.name == "Actions" or row.name == "Pull Requests") and row.status and row.status ~= "operational" then
			return `GitHub reports {string.gsub(row.status, "_", " ")} for {row.name}. PR updates may be delayed.`
		end
	end
	return nil
end

local logos = {
	claude = "agent-claude", codex = "agent-codex", gemini = "agent-gemini",
	cursor = "agent-cursor", copilot = "agent-copilot", opencode = "agent-opencode",
	droid = "agent-droid", kiro = "agent-kiro", qwen = "agent-qwen", amp = "agent-amp", grok = "agent-grok",
}

local function agentRow(agent, theme)
	local name = agent.name or agent.kind or ""
	if name == "herdr-acp" or name == "sheprd-acp" or name == "acp" then
		name = string.match(agent.pane_name or "", "^%a+") or name
	end
	name = string.upper(string.sub(name, 1, 1)) .. string.sub(name, 2)
	local icon = logos[string.lower(name)] or logos[string.lower(agent.kind or "")] or "message-circle"
	local title = agent.title or agent.pane_name or agent.name or "Agent"
	local prefix = name .. " · "
	if string.sub(title, 1, #prefix) == prefix then title = string.sub(title, #prefix + 1) end
	local place = agent.workspace_label or agent.project_name or agent.workspace or "Workspace"
	if name ~= "" then place ..= "  ·  " .. name end
	if agent.host and agent.host ~= "" and (agent.show_host or agent.host ~= "Local") then
		place ..= "  ·  " .. agent.host
	end
	return ui.row {
		class = "dashboard-task", align = "center", tooltip = title,
		to = "provider:sheprd", msg = { focus_pane = agent.pane, endpoint = agent.endpoint },
		ui.row {
			width = 32, height = 32, shrink = false, align = "center", justify = "center",
			style = { radius = 10, background = "warning/12" },
			ui.icon { icon, size = "large", style = { color = theme.dirty_ink or "warning" } },
		},
		ui.column {
			grow = true, style = { gap = 3 },
			ui.text { title, weight = "medium", truncate = true },
			ui.text { place, size = "small", tone = "muted", truncate = true },
		},
		if agent.time_label then caption(agent.time_label) else false,
		ui.icon { "chevron-right", size = "small", tone = "muted" },
	}
end

local function prRow(ws)
	return ui.row {
		class = "dashboard-task", align = "center",
		to = "provider:sheprd", msg = { focus_workspace = ws.id, endpoint = ws.endpoint },
		ui.icon { "git-pull-request", style = { color = ws.pr_color } },
		ui.text { ws.label or ws.branch or ws.repo or ws.id, truncate = true },
		ui.spacer(), ui.text { ws.pr, weight = "semibold", style = { color = ws.pr_color } },
	}
end

local pageSize = 6

local function queue(label, items, page, key, render, theme)
	local pages = math.max(1, math.ceil(#items / pageSize))
	page = math.clamp(math.floor(page), 1, pages)
	local list = ui.column {
		gap = "none", shrink = false,
		ui.row {
			align = "center", height = 36, style = { gap = 8, padding = { x = 6 } },
			ui.text { label, weight = "semibold", style = { font_size = 15 } },
			ui.row {
				style = { background = "muted-foreground/14", padding = { 2, 7 }, radius = 10 },
				ui.text { tostring(#items), weight = "semibold", size = "small" },
			},
			ui.spacer(),
			if pages > 1 then ui.row {
				align = "center", gap = "small",
				caption(`{page} / {pages}`),
				ui.button { icon = "chevron-left", small = true, variant = "ghost", tooltip = "Previous page",
					msg = { [key] = page - 1 }, disabled = page == 1 },
				ui.button { icon = "chevron-right", small = true, variant = "ghost", tooltip = "Next page",
					msg = { [key] = page + 1 }, disabled = page == pages },
			} else false,
		},
	}
	for i = (page - 1) * pageSize + 1, math.min(#items, page * pageSize) do
		table.insert(list, render(items[i], theme))
	end
	return list
end

local function activity(state, sheprd, theme)
	if not sheprd or not sheprd.workspaces then return caption("Waiting for workspace data…") end
	local agents, waiting, pulls = sheprd.agents or {}, {}, {}
	for _, agent in agents do
		if agent.status == "blocked" then table.insert(waiting, agent) end
	end
	for _, ws in sheprd.workspaces do
		if ws.pr then table.insert(pulls, ws) end
	end
	local alert = if #pulls > 0 then reviewAlert() else nil
	return ui.column {
		shrink = false, style = { gap = 16 },
		if #agents > 0 then overview(agents, waiting, theme) else caption("No agents in this view."),
		if #waiting > 0 then queue("Needs your input", waiting, state.waiting, "waiting", agentRow, theme)
		else ui.row {
			align = "center", ui.icon { "circle-check", style = { color = theme.success or "success" } },
			ui.text "No agents waiting for a reply",
		},
		if alert then ui.text { alert, size = "small", style = { color = theme.warning or "warning" } } else false,
		if #pulls > 0 then queue("Workspaces with PRs", pulls, state.pulls, "pulls", prRow, theme) else false,
	}
end

local function health(state, app, theme)
	local run = app.providers and app.providers.sheprd_data
	if run and run.state == "stopped" then
		return caption(run.reason or "Moondata stopped. Check Python 3 and MOONFRAME_ROOT.")
	end
	if not snapshot then return caption("Opening the Moondata catalog…") end
	local item = connector()
	if snapshot.error or not item or item.error then
		return caption(snapshot.error or (item and item.error) or snapshot.notice or "GitHub connector unavailable.")
	end
	local result = (item.allowed and snapshot.results.github) or {}
	local source = snapshot.catalog.github
	local sync = source and source.sync or {}
	local busy = state.pending or result.updating
	local services = ui.column { gap = "none" }
	local strip = ui.row { height = 10, shrink = false, style = { gap = 4 } }
	local count, affected = 0, 0
	for _, row in result.rows or {} do
		if row.name == "Visit www.githubstatus.com for more information" then continue end
		count += 1
		local ok = row.status == "operational"
		local color = if result.error then "muted-foreground"
			elseif ok then theme.success or "success" else theme.warning or "warning"
		local status = if ok then "Operational" else string.gsub(row.status or "unknown", "_", " ")
		local name = row.name or "Unknown service"
		if not ok then affected += 1 end
		table.insert(strip, ui.row {
			grow = true, height = 10, style = { background = color, radius = 3 },
			tooltip = `{name} · {status}`,
		})
		if state.expanded or not ok then
			table.insert(services, ui.row {
				height = 26, align = "center",
				ui.text { name, truncate = true, size = "small" }, ui.spacer(),
				ui.text { status, size = "small", style = { color = color } },
			})
		end
	end
	local summary = if affected == 0 then `{count} services operational` else `{affected} of {count} services affected`
	return ui.column {
		class = "dashboard-health", shrink = false,
		ui.row {
			align = "center", style = { gap = 8 },
			ui.icon { "brand-github", size = "large" },
			ui.text { "GitHub", weight = "semibold", style = { font_size = 15 } },
			ui.spacer(),
			if sync.checked then ui.text {
				"Checked " .. string.sub(sync.checked, -8), tooltip = sync.checked, tone = "muted", size = "small",
			} else false,
			if item.allowed then ui.button {
				icon = "refresh-cw", tooltip = "Refresh GitHub services", variant = "ghost", small = true,
				msg = "refresh", disabled = busy == true,
			} else false,
		},
		if busy then caption("Checking GitHub status…") else false,
		if result.error then caption((if result.rows then "Last saved data · " else "") .. result.error) else false,
		if result.rows and count == 0 then caption("No services returned.") else false,
		if count > 0 then strip else false,
		if count > 0 then ui.row {
			class = "dashboard-toggle", align = "center", msg = "services",
			tooltip = if state.expanded then "Collapse service list" else "Show all services",
			ui.text { summary, weight = "medium" }, ui.spacer(),
			ui.icon { if state.expanded then "chevron-up" else "chevron-down", tone = "muted" },
		} else false,
		if state.expanded or affected > 0 then services else false,
		if item.allowed then ui.row {
			align = "center", style = { padding = { 6, 0, 0, 0 }, border = "top", border_color = "border" },
			caption("Moondata"), ui.spacer(),
			ui.button {
				label = if state.review then "Hide access" else "Manage access", variant = "ghost", small = true,
				msg = "review",
			},
		} else false,
		if not item.allowed or state.review then ui.column {
			gap = "small",
			caption(item.target),
			caption(`Read service names and status on open. Reuse saved results for {item.ttl} seconds or refresh manually.`),
			caption(`Fields · {table.concat(item.fields, ", ")}`),
			caption("Other mods can see results. No workspace data is sent. Revoking removes the cache."),
			ui.button {
				label = if item.allowed then "Revoke read" else "Allow read",
				variant = if item.allowed then "outline" else "primary",
				to = provider, msg = { grant = "github", allow = not item.allowed, fingerprint = item.fingerprint },
			},
		} else false,
		if snapshot.notice and string.find(snapshot.notice, "Could not", 1, true) then caption(snapshot.notice) else false,
	}
end

return mod {
	subscribe = { "provider/sheprd_data" },
	subscribe_where = { ["provider/sheprd_data"] = { window = window } },
	styles = {
		[".dashboard-overview"] = {
			gradient = "135deg, #9974ff21, #9974ff05", border = true, border_color = "#9974ff38",
			radius = 16, padding = { 18, 20 }, gap = 24,
		},
		[".dashboard-task"] = { gap = 12, padding = { 9, 6 }, radius = 9 },
		[".dashboard-task:hover"] = { background = "secondary" },
		[".dashboard-toggle:hover"] = { opacity = 0.75 },
		[".dashboard-health"] = {
			background = "card", border = true, border_color = "border", radius = 14, padding = { 12, 16, 8, 16 }, gap = 10,
		},
	},
	init = function()
		return { visible = false }
	end,
	update = function(state, msg)
		if type(msg) == "table" and msg.visible ~= nil then
			state.visible = msg.visible == true
			state.waiting, state.pulls = 1, 1
			state.review, state.expanded = false, false
			snapshot = nil
			return selectSource(state, false, false)
		end
		if not state.visible then return end
		local before = connector()
		if type(msg) == "table" and msg.topic == "provider/sheprd_data" then
			snapshot = msg.value
			state.pending = false
			local item = connector()
			if not item or not item.allowed or snapshot.error then
				state.review, state.expanded = false, false
				return
			end
			local result = snapshot.results.github
			if not (before and before.allowed) and not (result and result.rows) then
				return selectSource(state, true, false)
			end
		elseif msg == "refresh" and before and before.allowed and not state.pending then
			return selectSource(state, true, true)
		elseif msg == "services" then
			state.expanded = not state.expanded
		elseif type(msg) == "table" and type(msg.waiting) == "number" then
			state.waiting = msg.waiting
		elseif type(msg) == "table" and type(msg.pulls) == "number" then
			state.pulls = msg.pulls
		elseif msg == "review" then
			state.review = not state.review
		end
	end,
	view = function(state, app)
		if not state.visible then return ui.column {} end
		local theme = app.sheprd_theme or {}
		return ui.column {
			grow = true, gap = "none", style = { background = theme.sidebar or "background" },
			ui.row {
				align = "center", height = 46, shrink = false,
				style = { padding = { x = 18 }, gap = 9, border = "bottom", border_color = "border" },
				ui.icon { "layout-grid", style = { color = theme.accent or "accent" } },
				ui.text { "Dashboard", weight = "bold", style = { font_size = 15 } }, ui.spacer(),
				ui.button { icon = "x", tooltip = "Close dashboard", variant = "ghost", to = "shell", msg = { dashboard = false } },
			},
			ui.column { grow = true, scroll = true, ui.column {
				shrink = false, style = { padding = { 18, 16, 48, 16 }, gap = 18 },
				activity(state, app.sheprd, theme),
				health(state, app, theme),
			} },
		}
	end,
}
