-- Reusable high-signal metadata row for Sheprd agent and workspace cards.
-- Prioritizes actionable engineering signals (diff counts, PR, dirty/ahead/behind,
-- draft state, notes, meaningful feature branches, remote hosts) and quiets or
-- hides auto-generated random worktree slugs (e.g. `worktree/brave-valley-b038`).

local function is_random_slug(s: string?): boolean
	if type(s) ~= "string" or s == "" then return false end
	local cleaned = string.gsub(string.lower(s), "^worktree[/%-]", "")
	return string.match(cleaned, "^[a-z]+%-[a-z]+%-[0-9a-f][0-9a-f][0-9a-f][0-9a-f]$") ~= nil
end

local function fmt_diff(val: any, prefix: string): string
	local s = tostring(val)
	if string.sub(s, 1, 1) == prefix then return s end
	return prefix .. s
end

local KNOWN_HARNESS = {
	claude = "Claude",
	codex = "Codex",
	gemini = "Gemini",
	antigravity = "Antigravity",
	opencode = "OpenCode",
	["herdr-acp"] = "ACP",
	["sheprd-acp"] = "ACP",
	acp = "ACP",
}

local function harness_name(a: any): string
	if type(a) ~= "table" then return "" end
	local raw = a.name or a.kind or "agent"
	if (raw == "herdr-acp" or raw == "sheprd-acp" or raw == "acp") and a.pane_name and a.pane_name ~= "" then
		local base = string.match(a.pane_name, "^([a-zA-Z]+)") or a.pane_name
		return KNOWN_HARNESS[string.lower(base)] or (string.upper(string.sub(base, 1, 1)) .. string.sub(base, 2))
	end
	-- Suppress launcher container hashes like `launcher-05d2beff7c524e9e8e0750e`
	if string.match(string.lower(raw), "%-[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]+") or #raw > 18 then
		local fallback = if type(a.kind) == "string" and a.kind ~= "" then a.kind else "agent"
		return KNOWN_HARNESS[string.lower(fallback)] or (string.upper(string.sub(fallback, 1, 1)) .. string.sub(fallback, 2))
	end
	return KNOWN_HARNESS[string.lower(raw)] or raw
end

return component {
	title = "Sheprd Meta Row",
	category = "Sheprd",
	icon = "git-branch",
	description = "High-signal metadata strip showing meaningful branch/note, diff counts, dirty/ahead/behind git state, PR badge, draft indicator, and harness while suppressing random worktree slug noise.",
	when = "Footer row of agent cards or workspace cards across Moonframe layouts.",
	props = {
		["ws"] = "workspace table from `app.sheprd` (optional)",
		["agent"] = "agent table from `app.sheprd` (optional)",
		["multi"] = "true when multiple hosts are connected (hides redundant `Local` when false)",
		["theme"] = "`app.sheprd_theme`",
		["show_branch"] = "show meaningful branch name (default true; random worktree slugs are suppressed)",
		["show_pr"] = "show PR number badge (default true)",
		["show_harness"] = "show agent harness badge on right (default true)",
		["show_host"] = "set false to hide host name inside host-scoped columns (default auto)",
		["hide_host"] = "set true to override host fallback and hide host/backend chips (e.g. Hide host mode)",
		["skip_note"] = "true when the workspace note is already shown as the card title",
	},
	example = {
		ws = { branch = "feat/relay-web-shares", added = "489", removed = "28", ahead = 2, pr = "#1931" },
		agent = { name = "Antigravity", drafted = false },
		multi = false,
		theme = {},
	},

	build = function(props)
		local ws = props.ws
		local a = props.agent
		local theme = props.theme or {}
		local show_branch = props.show_branch ~= false
		local show_pr = props.show_pr ~= false
		local show_harness = props.show_harness ~= false

		local left = {}
		local has_signal = false

		-- 1. Meaningful branch (never shout auto-generated `worktree/adj-noun-hex` slugs)
		if show_branch and ws and type(ws.branch) == "string" and ws.branch ~= "" and not is_random_slug(ws.branch) then
			if ws.branch ~= "main" and ws.branch ~= "master" then
				table.insert(left, ui.text { ws.branch, size = "small", tone = "muted", truncate = true })
				has_signal = true
			elseif not ws.linked then
				table.insert(left, ui.text { ws.branch, size = "small", tone = "muted", style = { opacity = 0.7 } })
				has_signal = true
			end
		end

		-- 2. User note (when not already used as title)
		if not props.skip_note and ws and type(ws.note) == "string" and ws.note ~= "" then
			table.insert(left, ui.text { ws.note, size = "small", tone = "muted", truncate = true })
			has_signal = true
		end

		-- 3. Live git diff (+added -removed) or dirty uncommitted marker
		local has_diff = ws and ((ws.added ~= nil and tostring(ws.added) ~= "0" and tostring(ws.added) ~= "+0")
			or (ws.removed ~= nil and tostring(ws.removed) ~= "0" and tostring(ws.removed) ~= "-0"))
		if has_diff then
			if ws.added ~= nil then
				table.insert(left, ui.text { fmt_diff(ws.added, "+"), size = "small", weight = "semibold", style = { color = theme.added or theme.success } })
			end
			if ws.removed ~= nil then
				table.insert(left, ui.text { fmt_diff(ws.removed, "-"), size = "small", weight = "semibold", style = { color = theme.removed or theme.danger } })
			end
			has_signal = true
		elseif ws and ws.dirty then
			table.insert(left, ui.text { "● dirty", size = "small", style = { color = theme.dirty_ink or theme.warning or theme.muted } })
			has_signal = true
		end

		-- 4. Ahead / behind commit divergence
		if ws and type(ws.ahead) == "number" and ws.ahead > 0 then
			table.insert(left, ui.text { `↑{ws.ahead}`, size = "small", tone = "muted" })
			has_signal = true
		end
		if ws and type(ws.behind) == "number" and ws.behind > 0 then
			table.insert(left, ui.text { `↓{ws.behind}`, size = "small", tone = "muted" })
			has_signal = true
		end

		-- 5. Progressive disclosure: host chip when project spans >1 host or non-local;
		-- backend chip (`H1` / `H2` / `tmux`) only when project spans >1 backend.
		-- An explicit `false` on `props.show_host`, `ws.show_host`, or `a.show_host`
		-- (or `props.hide_host == true`) overrides the multi/non-local fallback.
		local host = (ws and ws.host) or (a and a.host)
		local hide_host = props.hide_host == true
			or props.show_host == false
			or (ws and ws.show_host == false)
			or (a and a.show_host == false)
		local show_host = not hide_host and (
			(ws and ws.show_host == true)
			or (a and a.show_host == true)
			or (type(host) == "string" and host ~= "" and (props.multi == true or host ~= "Local"))
		)
		if show_host and type(host) == "string" and host ~= "" then
			table.insert(left, ui.text { host, size = "small", tone = "muted" })
			has_signal = true
		end
		local backend_label = (ws and ws.backend_label) or (a and a.backend_label)
		local show_backend = props.hide_host ~= true
			and ((ws and ws.show_backend == true) or (a and a.show_backend == true))
		if show_backend and type(backend_label) == "string" and backend_label ~= "" then
			table.insert(left, ui.row {
				shrink = false,
				style = {
					padding = { x = 4, y = 0 },
					radius = 4,
					background = theme.active,
				},
				ui.text { backend_label, size = "small", tone = "muted" },
			})
			has_signal = true
		end

		-- 6. Quiet fallback only when zero other signals exist (never shout random worktree names)
		if not has_signal and ws and not ws.linked and type(ws.branch) == "string" and ws.branch ~= "" then
			table.insert(left, ui.text { ws.branch, size = "small", tone = "muted", style = { opacity = 0.55 } })
		end

		local right = {}
		if show_pr and ws and ws.pr then
			table.insert(right, ui.text { ws.pr, size = "small", weight = "semibold", style = { color = ws.pr_color or theme.success } })
		end
		if a and a.drafted then
			table.insert(right, ui.text { "Draft", size = "small", weight = "semibold", style = { color = theme.accent } })
		end
		if show_harness and a then
			table.insert(right, ui.badge { harness_name(a) })
		end

		return ui.row {
			align = "center",
			gap = "small",
			ui.row { grow = true, align = "center", gap = "small", table.unpack(left) },
			table.unpack(right),
		}
	end,
}
