-- Settled Stream (2-Pane standalone) & Scoped Agents List (3-Pane middle column).
--
-- In 3-Pane mode:
--   • Minimal editorial cards: left-aligned color status dot + 3-line title preview + muted host
--   • No project filter chips, no agent harness names, no inline Settle buttons, no PR/diff clutter
--   • Hovering or selecting an agent highlights & scrolls to its worktree in the left Spaces pane
--   • Automatic settling + right-click context menu (Settle / Move to Active / Show in Spaces / Agent Actions)
--   • Default sort: Most Recent first, with iOS-style Recent / Priority / Workspace sort options
--
-- Standalone (the Settled Stream) draws rows as the phone apps do (sheprd-stream-row):
--   • Priority / Recent / Project and the `[sidebar] merge_hosts` mode are text buttons that rotate
--   • Lanes join agents of one space when the order splits them; dots on the edge jump to a row
--   • A composer under the list opens the New worktree window filled in (sheprd-stream-composer)

local SHEPRD = "provider:sheprd"
local agent_card = use "sheprd-agent-card"
local agent_filter = use "sheprd-agent-filter"
local agent_menu = use "sheprd-agent-menu"
local scope_bar = use "sheprd-scope-bar"
local settled_row = use "sheprd-settled-row"
local stream_row = use "sheprd-stream-row"
local stream_composer = use "sheprd-stream-composer"

local function is_random_slug(s: string?): boolean
	if type(s) ~= "string" or s == "" then return false end
	local cleaned = string.gsub(string.lower(s), "^worktree[/%-]", "")
	return string.match(cleaned, "^[a-z]+%-[a-z]+%-[0-9a-f][0-9a-f][0-9a-f][0-9a-f]$") ~= nil
end

local function smart_agent_title(a, ws, harness: string, hide_harness: boolean?): (string, boolean)
	local function usable(s: string?): boolean
		return type(s) == "string" and s ~= "" and not is_random_slug(s) and (not ws or s ~= ws.repo) and string.lower(s) ~= string.lower(harness)
	end
	if usable(a.title) then return a.title, false end
	if usable(a.tab) then return a.tab, false end
	if usable(a.pane_name) then return a.pane_name, false end
	if ws and ws.origin and ws.origin.title and ws.origin.title ~= "" then return ws.origin.title, false end
	if ws and ws.note and ws.note ~= "" then return ws.note, true end
	if usable(ws and ws.label) then return ws.label, false end
	if ws and ws.branch and ws.branch ~= "" and not is_random_slug(ws.branch) and ws.branch ~= "main" and ws.branch ~= "master" then return ws.branch, false end
	if hide_harness then
		if ws and ws.branch and ws.branch ~= "" then return ws.branch, false end
		if ws and ws.label and ws.label ~= "" then return ws.label, false end
		if a.workspace_label and a.workspace_label ~= "" then return a.workspace_label, false end
		return "Untitled session", false
	end
	local repo = (ws and ws.repo) or (if a.workspace_label and not is_random_slug(a.workspace_label) then a.workspace_label else nil)
	if repo and repo ~= "" then return `{harness} · {repo}`, false end
	return harness, false
end

local PRIORITY = { blocked = 0, done = 1, working = 2, idle = 3, unknown = 4 }
local PRIORITY_SECTIONS = {
	{ status = "blocked", title = "Needs you" },
	{ status = "done", title = "Done" },
	{ status = "working", title = "Working" },
	{ status = "idle", title = "Idle" },
}

local function build_workspace_index(sheprd)
	local by_key = {}
	local ws_order = {}
	local projects = {}
	local seen_proj = {}
	local seq = 0
	local function add_ws(ws, dev)
		local key = `{ws.endpoint or (dev and dev.id) or "local"}/{ws.id}`
		if not by_key[key] then
			seq += 1
			by_key[key] = { ws = ws, dev = dev, order = seq }
			ws_order[key] = seq
		elseif dev and not by_key[key].dev then
			by_key[key].dev = dev
		end
		local pid = ws.project_id or ws.repo or ws.label
		local pname = ws.project_name or ws.repo or ws.label
		if pid and not seen_proj[pid] then
			seen_proj[pid] = true
			table.insert(projects, {
				id = pid,
				name = pname or pid,
				color = ws.repo_tile and ws.repo_tile.background or nil,
			})
		end
	end
	for _, ws in sheprd.workspaces or {} do
		add_ws(ws, nil)
	end
	for _, dev in sheprd.devices or {} do
		for _, ws in dev.workspaces or {} do
			add_ws(ws, dev)
		end
	end
	return by_key, projects, ws_order
end

local function harness_name(agent)
	local raw = agent.name or agent.kind or "agent"
	if (raw == "herdr-acp" or raw == "sheprd-acp" or raw == "acp") and agent.pane_name and agent.pane_name ~= "" then
		local base = string.match(agent.pane_name, "^([a-zA-Z]+)") or agent.pane_name
		return string.upper(string.sub(base, 1, 1)) .. string.sub(base, 2)
	end
	return raw
end

local function shown_status(agent): string
	local st = agent.status or "idle"
	if st == "unknown" then return "idle" end
	if st == "idle" and agent.unread then return "done" end
	return st
end

local function status_color(status, theme, unread)
	local sc = theme.status or {}
	if status == "blocked" then return sc.blocked or theme.danger or "#dc3545"
	elseif status == "done" or (status == "idle" and unread) then return sc.done or theme.success or "#0d9488"
	elseif status == "working" then return sc.working or theme.warning or "#c98a00"
	end
	return theme.subtext or theme.muted
end

-- Which Android-style agent list the sidebar layout asks for: separate
-- cards for the roomy rounded layouts, one block per section for normal
-- rounded, tight one-line cards for compact, and edge-to-edge rows split by
-- hairlines for every other flat layout.
local function agent_look(layout): string
	local name = layout and layout.name or "normal"
	if name == "compact" or name == "compact-rounded" then
		return "compact"
	elseif name == "comfortable-rounded" or name == "orca" then
		return "cards"
	elseif name == "normal-rounded" then
		return "grouped"
	end
	return "flat"
end

local function agent_key(agent)
	return `{agent.endpoint or "local"}/{agent.pane or agent.workspace or agent.name or "a"}`
end

local function plain_key(prefix: string, raw: string): string
	local clean = string.gsub(raw, "[^%w%-_]", "_")
	local full = prefix .. "_" .. clean
	if #full <= 64 then return full end
	return prefix .. "_" .. string.sub(clean, -(63 - #prefix))
end

local function sort_newest_first(list)
	table.sort(list, function(a, b)
		local ra = tonumber(a.agent.recency) or 0
		local rb = tonumber(b.agent.recency) or 0
		if ra ~= rb then return ra > rb end
		if a.sort_title ~= b.sort_title then return a.sort_title < b.sort_title end
		return a.key < b.key
	end)
end

local function clamp_sort(val: any): string
	if val == "priority" or val == "workspace" or val == "recent" then return val end
	return "recent"
end

local function build_ios_sections(items, sort_mode: string)
	local favs = {}
	local rest = {}
	for _, item in ipairs(items) do
		if item.agent.favorite == true then
			table.insert(favs, item)
		else
			table.insert(rest, item)
		end
	end
	sort_newest_first(favs)
	sort_newest_first(rest)

	local sections = {}
	if #favs > 0 then
		table.insert(sections, { id = "favorites", title = "Favorites", items = favs, status = nil })
	end

	if sort_mode == "recent" then
		if #rest > 0 then
			table.insert(sections, { id = "recent", title = nil, items = rest, status = nil })
		end
	elseif sort_mode == "priority" then
		for _, spec in ipairs(PRIORITY_SECTIONS) do
			local matching = {}
			for _, item in ipairs(rest) do
				if shown_status(item.agent) == spec.status then
					table.insert(matching, item)
				end
			end
			if #matching > 0 then
				table.insert(sections, { id = spec.status, title = spec.title, items = matching, status = spec.status })
			end
		end
	elseif sort_mode == "workspace" then
		local by_group = {}
		local order = {}
		for _, item in ipairs(rest) do
			local gid = item.ws_key
			local g = by_group[gid]
			if not g then
				g = { id = gid, title = item.ws_title, order = item.ws_order, items = {} }
				by_group[gid] = g
				table.insert(order, g)
			end
			table.insert(g.items, item)
		end
		table.sort(order, function(a, b)
			if a.order ~= b.order then return a.order < b.order end
			return a.title < b.title
		end)
		for _, g in ipairs(order) do
			table.insert(sections, { id = g.id, title = g.title, items = g.items, status = nil })
		end
	end
	return sections
end

-- The Settled Stream's orders, each followed by the next a click picks.
local STREAM_SORTS = { priority = "recent", recent = "project", project = "priority" }
local STREAM_SORT_LABELS = { priority = "Priority", recent = "Recent", project = "Project" }
-- `[sidebar] merge_hosts` as the host button names and rotates it.
local HOST_MODES = {
	merged = { label = "Merged", next = "hide_host" },
	hide_host = { label = "Hide hosts", next = "by_host" },
	by_host = { label = "By host", next = "merged" },
}

local function clamp_stream_sort(val: any): string
	return if type(val) == "string" and STREAM_SORTS[val] then val else "priority"
end

local function order_items(list, sort_mode: string)
	if sort_mode == "recent" then
		sort_newest_first(list)
		return
	end
	table.sort(list, function(a, b)
		if sort_mode == "project" and a.proj ~= b.proj then return a.proj < b.proj end
		local pa = PRIORITY[shown_status(a.agent)] or 4
		local pb = PRIORITY[shown_status(b.agent)] or 4
		if pa ~= pb then return pa < pb end
		local ra, rb = tonumber(a.agent.recency) or 0, tonumber(b.agent.recency) or 0
		if ra ~= rb then return ra > rb end
		return a.key < b.key
	end)
end

-- A section per `field` value (host or project), Local first, rows in `sort_mode`.
local function grouped_sections(items, field: string, sort_mode: string)
	local groups, order = {}, {}
	for _, item in ipairs(items) do
		local name = item[field]
		local g = groups[name]
		if not g then
			g = { id = `{field}:{name}`, title = name, items = {} }
			groups[name] = g
			table.insert(order, g)
		end
		table.insert(g.items, item)
	end
	table.sort(order, function(a, b)
		if (a.title == "Local") ~= (b.title == "Local") then return a.title == "Local" end
		return a.title < b.title
	end)
	for _, g in ipairs(order) do
		order_items(g.items, sort_mode)
	end
	return order
end

local function stream_sections(items, sort_mode: string, by_host: boolean)
	if by_host then return grouped_sections(items, "host", sort_mode) end
	if sort_mode == "project" then return grouped_sections(items, "proj", "priority") end
	return build_ios_sections(items, sort_mode)
end

-- Gives every entry its gutter pieces when agents of one space sit apart:
-- a lane per such space (as many as there are colors), from its first row
-- to its last, with a dot on each of its rows.
local function assign_lanes(entries, colors)
	local rows, order = {}, {}
	for i, entry in ipairs(entries) do
		if entry.kind == "row" then
			local key = entry.item.ws_key
			if not rows[key] then
				rows[key] = {}
				table.insert(order, key)
			end
			table.insert(rows[key], i)
		end
	end
	local lanes = {}
	for _, key in ipairs(order) do
		local list = rows[key]
		if #list > 1 and #lanes < #colors then
			table.insert(lanes, { key = key, first = list[1], last = list[#list], color = colors[#lanes + 1] })
		end
	end
	if #lanes == 0 then return end
	for i, entry in ipairs(entries) do
		local pieces = {}
		for _, lane in ipairs(lanes) do
			table.insert(pieces, {
				color = lane.color,
				up = i > lane.first and i <= lane.last,
				down = i >= lane.first and i < lane.last,
				dot = entry.kind == "row" and entry.item.ws_key == lane.key,
			})
		end
		entry.lanes = pieces
	end
end

return mod {
	init = function(previous)
		return {
			active = if previous and previous.active ~= nil then previous.active else true,
			project = previous and previous.project or "all",
			host = previous and previous.host or "all",
			filter_menu = false,
			query = "",
			settled = previous and previous.settled or {},
			settled_folded = previous and previous.settled_folded or false,
			unread_only = previous and previous.unread_only or false,
			three_pane = previous and previous.three_pane or false,
			scope = previous and previous.scope or nil,
			cleared_pick_seq = previous and previous.cleared_pick_seq or 0,
			sort = clamp_sort(previous and previous.sort),
			stream_sort = clamp_stream_sort(previous and previous.stream_sort),
			prompt = previous and previous.prompt or "",
			new_project = previous and previous.new_project or nil,
			new_host = previous and previous.new_host or nil,
			composer_menu = nil,
			jump = nil,
			jump_seq = previous and previous.jump_seq or 0,
			menu_key = nil,
			menu_target = nil,
		}
	end,

	update = function(state, msg)
		if type(msg) ~= "table" then return end
		if msg.active ~= nil then
			state.active = msg.active == true
		elseif msg.three_pane ~= nil then
			state.three_pane = msg.three_pane == true
			if not state.three_pane then
				state.scope = nil
				state.menu_key = nil
				state.menu_target = nil
			end
		elseif msg.set_scope ~= nil then
			if type(msg.set_scope) == "table" and msg.set_scope.kind and msg.set_scope.kind ~= "all" then
				state.scope = msg.set_scope
			else
				state.scope = nil
			end
			state.menu_key = nil
			state.menu_target = nil
		elseif msg.clear_scope then
			state.scope = nil
			if type(msg.clear_seq) == "number" then
				state.cleared_pick_seq = msg.clear_seq
			end
		elseif msg.set_sort then
			state.sort = clamp_sort(msg.set_sort)
		elseif msg.cycle_sort then
			state.stream_sort = STREAM_SORTS[clamp_stream_sort(state.stream_sort)]
		elseif msg.prompt_edit then
			state.prompt = msg.value or ""
		elseif msg.composer_menu then
			state.composer_menu = if state.composer_menu == msg.composer_menu then nil else msg.composer_menu
		elseif msg.close_composer_menu then
			state.composer_menu = nil
		elseif msg.pick_project then
			state.new_project, state.new_host, state.composer_menu = msg.pick_project, nil, nil
		elseif msg.pick_host then
			state.new_host, state.composer_menu = msg.pick_host, nil
		elseif msg.jump then
			state.jump_seq += 1
			state.jump = { row = msg.jump, seq = state.jump_seq }
		elseif msg.start_new then
			local target = msg.start_new
			local prompt = state.prompt or ""
			-- An open draft keeps the text here: the app refuses to replace it.
			state.prompt, state.composer_menu = if target.keep then prompt else "", nil
			return state, {
				{ to = SHEPRD, msg = { new_worktree_for = target.workspace, endpoint = target.endpoint, host = target.host, prompt = prompt } },
			}
		elseif msg.project then
			state.project = msg.project
			state.filter_menu = false
		elseif msg.toggle_filter_menu then
			state.filter_menu = not state.filter_menu
		elseif msg.close_filter_menu then
			state.filter_menu = false
		elseif msg.set_host then
			state.host = msg.set_host
			state.filter_menu = false
		elseif msg.clear_filters then
			state.host, state.project, state.unread_only, state.filter_menu = "all", "all", false, false
		elseif msg.query ~= nil then
			state.query = msg.value or ""
		elseif msg.clear_query then
			state.query = ""
		elseif msg.toggle_unread then
			state.unread_only = not state.unread_only
			state.filter_menu = false
		elseif msg.toggle_settled_fold then
			state.settled_folded = not state.settled_folded
		elseif msg.settle then
			state.settled[msg.settle] = true
		elseif msg.wake then
			state.settled[msg.wake] = nil
		elseif msg.open_menu then
			state.menu_key = msg.open_menu.key
			state.menu_target = msg.open_menu
		elseif msg.close_menu then
			state.menu_key = nil
			state.menu_target = nil
		elseif msg.menu_pick and state.menu_target then
			local target = state.menu_target
			local pick = msg.menu_pick
			state.menu_key = nil
			state.menu_target = nil
			if pick == "settle" then
				state.settled[target.key] = true
			elseif pick == "wake" then
				state.settled[target.key] = nil
			elseif pick == "reveal" then
				return state, {
					{ to = SHEPRD, msg = { reveal_workspace = target.workspace, endpoint = target.endpoint } },
				}
			elseif pick == "open" then
				state.settled[target.key] = nil
				return state, {
					{ to = SHEPRD, msg = { clear_reveal_workspace = true } },
					{ to = SHEPRD, msg = { focus_pane = target.pane, endpoint = target.endpoint } },
				}
			elseif pick == "pane_menu" then
				return state, {
					{ to = SHEPRD, msg = { menu = "agent", pane = target.pane, endpoint = target.endpoint } },
				}
			end
		elseif msg.select_agent then
			local pick = msg.select_agent
			state.settled[pick.key] = nil
			state.menu_key = nil
			state.menu_target = nil
			return state, {
				{ to = SHEPRD, msg = { clear_reveal_workspace = true } },
				{ to = SHEPRD, msg = { focus_pane = pick.pane, endpoint = pick.endpoint } },
			}
		elseif msg.focus_and_wake then
			state.settled[msg.focus_and_wake.key] = nil
			return state, {
				{ to = SHEPRD, msg = { clear_reveal_workspace = true } },
				{ to = SHEPRD, msg = { focus_pane = msg.focus_and_wake.pane, endpoint = msg.focus_and_wake.endpoint } },
			}
		end
	end,

	view = function(state, app)
		if not state.active then return ui.column {} end
		local sheprd = app.sheprd or { agents = {}, workspaces = {}, devices = {} }
		local theme = app.sheprd_theme or {}
		local ws_index, _, ws_order = build_workspace_index(sheprd)
		local q = string.lower(state.query or "")
		local is_3p = state.three_pane == true
		local sidebar_pick = sheprd.sidebar_pick
		local pick_seq = if type(sidebar_pick) == "table" and type(sidebar_pick.seq) == "number" then sidebar_pick.seq else 0
		local pick_scope = if is_3p and pick_seq > (state.cleared_pick_seq or 0) then sidebar_pick else nil
		local scope = if is_3p then (pick_scope or state.scope) else nil
		local sort_mode = clamp_sort(state.sort)
		local stream_sort = clamp_stream_sort(state.stream_sort)
		local host_mode = if sheprd.merge_hosts == false then "by_host" elseif sheprd.hide_host == true then "hide_host" else "merged"
		local by_host = host_mode == "by_host" and sheprd.multi == true
		-- The Settled Stream's host filter, offered once agents span hosts;
		-- a host that went away shows every host again.
		local hosts, host_index = {}, {}
		for _, dev in sheprd.devices or {} do
			if dev.id and not host_index[dev.id] then
				host_index[dev.id] = { id = dev.id, label = dev.label or dev.id, count = 0 }
				table.insert(hosts, host_index[dev.id])
			end
		end
		local host_pick = if not is_3p and host_index[state.host] then state.host else "all"

		-- The filter menu's projects, one per name across hosts, busiest first.
		local projects_by_name, project_choices, unread_count = {}, {}, 0

		-- Partition agents into Active vs Settled
		local active_items = {}
		local settled_items = {}
		for _, agent in sheprd.agents or {} do
			local key = agent_key(agent)
			local ep = agent.endpoint or "local"
			local wkey = `{ep}/{agent.workspace or ""}`
			local ws_entry = ws_index[wkey]
			local ws = ws_entry and ws_entry.ws
			local harness = harness_name(agent)
			local proj_id = (ws and ws.project_id) or agent.project_id or (ws and ws.repo_key) or (ws and ws.repo) or (if agent.workspace_label and not is_random_slug(agent.workspace_label) then agent.workspace_label else "Workspace")
			local proj = (ws and ws.project_name) or agent.project_name or (ws and ws.repo) or (if agent.workspace_label and not is_random_slug(agent.workspace_label) then agent.workspace_label else "Workspace")
			local title, used_note = smart_agent_title(agent, ws, harness, is_3p)
			local branch = (ws and ws.branch) or agent.workspace_label or ""
			local space = if ws and ws.linked == true then (ws.label or branch) elseif branch ~= "" then branch else nil
			local host = (ws and ws.host) or agent.host or (ws_entry and ws_entry.dev and ws_entry.dev.label) or "Local"
			local ws_title = if ws and ws.linked == true then (ws.label or branch or proj)
				elseif ws then `{proj} · {if ws.branch == "master" then "master" else "main"}`
				else (agent.workspace_label or proj)

			local preview_text = nil
			if type(agent.preview) == "string" and agent.preview ~= "" then
				preview_text = agent.preview
			elseif ws and type(ws.note) == "string" and ws.note ~= "" and ws.note ~= title then
				preview_text = ws.note
			elseif agent.status == "working" then
				preview_text = if type(agent.state) == "string" and agent.state ~= "" then agent.state else "Working…"
			end
			local time_label = if type(agent.time_label) == "string" and agent.time_label ~= "" then agent.time_label else nil

			local matches_scope = true
			if scope then
				if scope.kind == "host" then
					matches_scope = ep == scope.endpoint
				elseif scope.kind == "project" then
					local ep_ok = scope.endpoint == nil or ep == scope.endpoint
					local pid_ok = proj_id == scope.project_id
						or proj == scope.project_id
						or (ws and ws.repo == scope.project_id)
						or (ws and ws.repo == scope.label)
					matches_scope = ep_ok and pid_ok
				elseif scope.kind == "workspace" then
					matches_scope = ep == scope.endpoint and (agent.workspace or "") == scope.workspace
				end
			elseif not is_3p then
				matches_scope = (state.project == "all" or proj == state.project)
					and (host_pick == "all" or ep == host_pick)
				if host_index[ep] then host_index[ep].count += 1 end
				local choice = projects_by_name[proj]
				if not choice then
					choice = { id = proj, label = proj, count = 0 }
					projects_by_name[proj] = choice
					table.insert(project_choices, choice)
				end
				choice.count += 1
				if agent.unread == true or agent.status == "blocked" then unread_count += 1 end
			end
			local hay = string.lower(`{proj} {title} {preview_text or ""} {branch} {host} {agent.name or ""} {(ws and ws.pr) or ""} {(ws and ws.note) or ""}`)
			local matches_q = q == "" or string.find(hay, q, 1, true) ~= nil
			local matches_unread = (not state.unread_only) or agent.unread == true or agent.status == "blocked"

			if matches_scope and matches_q and matches_unread then
				local is_settled = state.settled[key] == true
				if agent.status == "blocked" or agent.status == "working" then
					is_settled = false
				end
				local item = {
					agent = agent,
					key = key,
					ep = ep,
					ws = ws,
					ws_key = wkey,
					ws_order = ws_order[wkey] or 999999,
					ws_title = ws_title,
					proj_id = proj_id,
					proj = proj,
					title = title,
					preview = preview_text,
					time_label = time_label,
					sort_title = string.lower(title),
					used_note = used_note,
					branch = branch,
					space = space,
					host = host,
				}
				if is_settled then
					table.insert(settled_items, item)
				else
					table.insert(active_items, item)
				end
			end
		end

		table.sort(project_choices, function(a, b)
			if a.count ~= b.count then return a.count > b.count end
			return a.label < b.label
		end)

		local entries = {}

		local look = agent_look(sheprd.layout)
		if is_3p then
			local compact = look == "compact"
			local sections = build_ios_sections(active_items, sort_mode)
			for _, sec in ipairs(sections) do
				if sec.title then
					table.insert(entries, { kind = "section", sec = sec, height = 28 })
				end
				local count = #sec.items
				for index, item in ipairs(sec.items) do
					local has_preview = item.preview ~= nil and item.preview ~= ""
					local sub_text = if has_preview then `{item.host} · {item.preview}` else item.host
					local title_rows = if compact or #item.title <= 24 then 1 else 2
					local sub_rows = if compact or not has_preview then 1 elseif #sub_text <= 34 then 2 else 3
					local height = (if compact then 20 else 26) + title_rows * 19 + sub_rows * 16
					table.insert(entries, {
						kind = "card_3p",
						item = item,
						sub_text = sub_text,
						sub_lines = if compact or not has_preview then 1 else 3,
						title_lines = if compact then 1 else 2,
						pos = if count == 1 then "single" elseif index == 1 then "first" elseif index == count then "last" else "middle",
						height = height,
					})
				end
			end
		else
			for _, sec in ipairs(stream_sections(active_items, stream_sort, by_host)) do
				if sec.title then
					table.insert(entries, { kind = "section", sec = sec, height = 28 })
				end
				for _, item in ipairs(sec.items) do
					local title_lines = if #item.title <= 34 then 1 else 2
					local has_preview = item.preview ~= nil and item.preview ~= ""
					local preview_lines = if not has_preview then 0 elseif #item.preview <= 44 then 1 else 2
					table.insert(entries, {
						kind = "row",
						item = item,
						title_lines = title_lines,
						preview_lines = math.max(preview_lines, 1),
						height = 36 + title_lines * 19 + preview_lines * 16,
					})
				end
			end
			if stream_sort ~= "project" then
				local t = theme.lanes or {}
				assign_lanes(entries, if #t > 0 then t else { theme.unread or "#3b82f6", theme.accent or "#a855f7" })
			end
		end

		if #entries == 0 then
			table.insert(entries, {
				kind = if scope and scope.kind == "workspace" then "empty_ws" else "empty",
				height = if scope and scope.kind == "workspace" then 84 else 48,
			})
		end

		-- Settled section (always shown in standalone; shown in 3-Pane when any settled items exist)
		if (not is_3p) or #settled_items > 0 then
			sort_newest_first(settled_items)
			table.insert(entries, { kind = "settled_header", height = 36 })
			if not state.settled_folded then
				for _, item in ipairs(settled_items) do
					table.insert(entries, {
						kind = if is_3p then "settled_3p" else "settled_2p",
						item = item,
						height = 32,
					})
				end
			end
		end

		local function render_entry(entry)
			if entry.kind == "section" then
				local sec = entry.sec
				local gutter = {}
				for _, lane in ipairs(entry.lanes or {}) do
					local line = if lane.up and lane.down then lane.color else nil
					table.insert(gutter, ui.column { width = 9, shrink = false, align = "center", ui.row { width = 2, grow = true, style = { background = line } } })
				end
				return ui.row {
					key = plain_key("sec", sec.id), class = if is_3p then nil else "mf-stream-item",
					align = "stretch",
					gap = "none",
					if #gutter > 0 then ui.row { shrink = false, gap = "none", align = "stretch", style = { padding = { left = 4 } }, table.unpack(gutter) } else false,
					ui.row {
					grow = true,
					align = "center",
					gap = "small",
					shrink = false,
					style = { padding = { x = 12, top = 6, bottom = 2 } },
					if sec.status then ui.row { width = 6, height = 6, shrink = false, style = { radius = 3, background = status_color(sec.status, theme, false) } } else false,
					ui.text { sec.title, size = "small", weight = "semibold", tone = "muted", truncate = true },
					ui.spacer(),
					ui.text { tostring(#sec.items), size = "small", tone = "muted" },
					},
				}
			elseif entry.kind == "card_3p" then
				local item = entry.item
				local a = item.agent
				local st = a.status or "idle"
				local card = agent_card {
					look = look,
					pos = entry.pos,
					selected = a.focused == true,
					unread = a.unread == true,
					-- The status bar; an idle agent has none, but keeps its room
					-- so every title starts at the same place.
					rail = if st == "idle" and not a.unread then nil else status_color(st, theme, a.unread),
					theme = theme,
					msg = {
						select_agent = {
							pane = a.pane,
							endpoint = item.ep,
							workspace = a.workspace,
							project_id = item.proj_id,
							key = item.key,
							status = st,
							unread = a.unread == true,
						},
					},
					ui.column {
						grow = true,
						style = { gap = 2 },
						ui.row {
							align = "start",
							gap = "small",
							ui.row {
								grow = true,
								ui.text {
									item.title,
									lines = entry.title_lines,
									weight = if a.unread then "semibold" else "medium",
								},
							},
							if a.drafted then ui.icon { name = "pencil", size = "small", tooltip = "Draft not sent", style = { color = theme.accent } } else false,
							if item.time_label then ui.text {
								item.time_label,
								size = "small",
								weight = if a.unread then "semibold" else "normal",
								style = { color = if a.unread then theme.accent else theme.muted, opacity = if a.unread then 1 else 0.72 },
							} else false,
						},
						ui.text {
							entry.sub_text,
							size = "small",
							tone = if a.unread then nil else "muted",
							lines = entry.sub_lines,
						},
					},
				}
				return ui.column {
					key = plain_key("ag", item.key),
					grow = true,
					gap = "none",
					agent_menu {
						open = state.menu_key == item.key,
						settled = false,
						context = { open_menu = { key = item.key, pane = a.pane, endpoint = item.ep, workspace = a.workspace, project_id = item.proj_id, settled = false } },
						theme = theme,
						card,
					},
				}
			elseif entry.kind == "row" then
				local item = entry.item
				local a = item.agent
				local ws = item.ws
				-- The host as Merge hosts and the Hide host setting allow.
				local hidden = (ws and ws.show_host == false) or a.show_host == false
				local shown = host_mode == "merged" and not hidden and (sheprd.multi == true or item.host ~= "Local")
				local row_el = ui.row {
					grow = true,
					cursor = "pointer",
					msg = { select_agent = { pane = a.pane, endpoint = item.ep, key = item.key } },
					stream_row {
						title = item.title,
						preview = item.preview,
						project = item.proj,
						space = item.space,
						host = if shown then item.host else nil,
						status = shown_status(a),
						pr = ws and ws.pr,
						pr_color = ws and ws.pr_color,
						time_label = item.time_label,
						unread = a.unread == true,
						drafted = a.drafted == true,
						selected = a.focused == true,
						title_lines = entry.title_lines,
						preview_lines = entry.preview_lines,
						lanes = entry.lanes,
						theme = theme,
					},
				}
				return ui.column {
					key = plain_key("ag2", item.key), class = "mf-stream-item",
					style = { background = theme.sidebar }, -- opaque, as rows pass over each other
					grow = true,
					gap = "none",
					agent_menu {
						open = state.menu_key == item.key,
						settled = false,
						context = { open_menu = { key = item.key, pane = a.pane, endpoint = item.ep, workspace = a.workspace, project_id = item.proj_id, settled = false } },
						theme = theme,
						row_el,
					},
				}
			elseif entry.kind == "empty_ws" then
				return ui.column {
					align = "center",
					gap = "small",
					padding = "normal",
					ui.text { "No active agents in this worktree", size = "small", tone = "muted" },
					ui.row {
						shrink = false,
						msg = { focus_workspace = scope.workspace, endpoint = scope.endpoint },
						to = SHEPRD,
						style = {
							padding = { x = 10, y = 4 },
							radius = 7,
							border = "all",
							border_color = theme.active,
							background = theme.surface,
						},
						ui.text { "Open workspace", size = "small", weight = "semibold" },
					},
				}
			elseif entry.kind == "empty" then
				return ui.row {
					padding = "normal",
					justify = "center",
					ui.text { "All clear — zero active agents match filter", size = "small", tone = "muted" },
				}
			elseif entry.kind == "settled_header" then
				return ui.column {
					key = "settled_header", class = if is_3p then nil else "mf-stream-item",
					gap = "none",
					style = { padding = { x = 8, top = 6, bottom = 2 } },
					ui.row {
						align = "center",
						gap = "small",
						msg = { toggle_settled_fold = true },
						style = {
							padding = { top = 8, bottom = 4, x = 4 },
							border = "top",
							border_color = theme.active,
						},
						ui.text { "Settled", size = "small", weight = "semibold", tone = "muted" },
						ui.spacer(),
						ui.text { `{#settled_items} {if state.settled_folded then "▸" else "▾"}`, size = "small", tone = "muted" },
					},
				}
			else
				local item = entry.item
				local a = item.agent
				local ws = item.ws
				local is_3p_row = entry.kind == "settled_3p"
				local row_el = settled_row {
					title = item.title,
					focused = a.focused == true,
					-- 3-Pane names the host; the Settled Stream the agent and its repository's tile.
					trailing = if is_3p_row then item.host else harness_name(a),
					tile = if not is_3p_row and ws and ws.repo_tile then ws.repo_tile.background else nil,
					msg = { focus_and_wake = { key = item.key, pane = a.pane, endpoint = item.ep, workspace = a.workspace, project_id = item.proj_id } },
					context = if is_3p_row then nil else { menu = "agent", pane = a.pane, endpoint = a.endpoint },
					theme = theme,
				}
				return ui.column {
					key = plain_key(if is_3p_row then "set" else "set2", item.key),
					gap = "none",
					style = { padding = { x = 8, y = 1 } },
					if is_3p_row then agent_menu {
						open = state.menu_key == item.key,
						settled = true,
						context = { open_menu = { key = item.key, pane = a.pane, endpoint = item.ep, workspace = a.workspace, project_id = item.proj_id, settled = true } },
						theme = theme,
						row_el,
					} else row_el,
				}
			end
		end

		-- The edge's dots, one per agent in the list's order, each jumping to its row.
		local dots, focused_project = {}, nil
		for i, entry in ipairs(if is_3p then {} else entries) do
			if entry.kind == "row" and #dots < 80 then
				local a = entry.item.agent
				local st = shown_status(a)
				if a.focused then focused_project = entry.item.proj_id end
				table.insert(dots, ui.row {
					width = 6, height = 6, shrink = false, cursor = "pointer", msg = { jump = i }, tooltip = entry.item.title,
					style = { radius = 3, background = if st == "idle" and not a.unread then theme.active else status_color(st, theme, a.unread) },
				})
			elseif entry.kind == "section" and #dots > 0 then
				table.insert(dots, ui.row { height = 2, shrink = false })
			end
		end
		local function cycler(text: string, msg, to: string?, tip: string)
			return ui.row {
				class = "mf-chip", shrink = false, cursor = "pointer", msg = msg, to = to, tooltip = tip,
				style = { padding = { x = 5, y = 4 }, radius = 6 },
				ui.text { text, size = "small", weight = "medium", tone = "muted" },
			}
		end

		return ui.column {
			class = "mf-settled-rail",
			grow = true,
			gap = "none",
			style = { background = theme.sidebar },
			-- Top Search + Unread toggle + New Agent
			ui.row {
				align = "center",
				gap = "small",
				padding = "small",
				style = if is_3p then nil else { border = "bottom", border_color = theme.active },
				ui.row {
					grow = true,
					ui.input {
						id = "settled-search",
						value = state.query,
						placeholder = if is_3p then "Filter agents…" else "Filter agents, branches…",
						change = { query = true },
						keys = { escape = { clear_query = true } },
					},
				},
				if is_3p then ui.row {
					class = "mf-chip",
					shrink = false,
					msg = { toggle_unread = true },
					tooltip = "Show unread & blocked only",
					style = {
						padding = { x = 7, y = 5 },
						radius = 7,
						border = "all",
						border_color = if state.unread_only then theme.accent else theme.active,
						background = if state.unread_only then theme.accent else theme.surface,
					},
					ui.text { "●", size = "small", style = { color = if state.unread_only then theme.on_accent else (theme.unread or theme.accent) } },
				} else agent_filter {
					hosts = hosts,
					host = host_pick,
					projects = project_choices,
					project = state.project,
					unread_only = state.unread_only,
					unread = unread_count,
					open = state.filter_menu,
					theme = theme,
				},
				if is_3p then ui.row {
					class = "mf-chip",
					shrink = false,
					msg = { command = "new_worktree" },
					to = SHEPRD,
					tooltip = "New worktree + agent",
					style = { padding = { x = 7, y = 5 }, radius = 7, border = "all", border_color = theme.active, background = theme.surface },
					ui.text { "+", size = "small", weight = "bold" },
				} else cycler(STREAM_SORT_LABELS[stream_sort], { cycle_sort = true }, nil, "Sort: click for the next order"),
				if not is_3p and sheprd.multi == true then cycler(HOST_MODES[host_mode].label, { set_merge_hosts = HOST_MODES[host_mode].next }, SHEPRD, "Hosts: click for the next grouping") else false,
			},
			-- 3-Pane: iOS-style sort bar (Recent / Priority / Workspace) + optional scope pill
			-- Standalone Settled Stream: filtered from the menu beside the search field
			if is_3p then scope_bar { sort = sort_mode, scope = scope, clear_seq = pick_seq, theme = theme } else false,
			-- Virtualized scrollable cards + Settled history
			ui.row {
				grow = true,
				align = "stretch",
				gap = "none",
				ui.list {
					id = if is_3p then "settled-3p" else "settled-2p",
					grow = true,
					count = #entries,
					row_height = function(i) return entries[i].height end,
					row = function(i) return render_entry(entries[i]) end,
					scroll_to = if is_3p then nil else state.jump,
					style = { padding = { y = 4 } },
				},
				if #dots > 0 then ui.column { shrink = false, align = "center", style = { gap = 4, padding = { x = 4, y = 8 } }, table.unpack(dots) } else false,
			},
			if is_3p then false else stream_composer {
				prompt = state.prompt,
				sheprd = sheprd,
				project = state.new_project,
				focused_project = focused_project,
				host = state.new_host,
				menu = state.composer_menu,
				draft_open = app.sheprd_new_worktree ~= nil,
				theme = theme,
			},
			-- Compact footer summary
			ui.row {
				align = "center",
				justify = "between",
				shrink = false,
				style = { padding = { x = 10, y = 6 }, border = "top", border_color = theme.active },
				ui.text {
					if #settled_items > 0 then `{#active_items} active · {#settled_items} settled` else `{#active_items} agents`,
					size = "small",
					tone = "muted",
				},
				ui.text { `{#(sheprd.devices or {})} hosts`, size = "small", tone = "muted" },
			},
		}
	end,
}
