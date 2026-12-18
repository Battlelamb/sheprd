-- Top-right live Window Layout Switcher, Customize visibility picker,
-- Full-View/Split toggle for command-center layouts, and `+ New` custom layout creator.

local LEFT_OPTIONS = {
	{ id = "none", label = "None" },
	{ id = "settled_agents", label = "Settled" },
	{ id = "classic_stack", label = "Classic" },
	{ id = "three_pane", label = "3-Pane" },
	{ id = "worktrees", label = "Worktrees" },
	{ id = "agents", label = "Agents" },
	{ id = "project_dock", label = "Dock" },
	{ id = "host_dock", label = "Host Dock" },
	{ id = "host_matrix", label = "Host Matrix" },
	{ id = "war_room", label = "War Room" },
	{ id = "spaces_peek", label = "Spaces" },
	{ id = "issue_ledger", label = "Issues" },
	{ id = "swarm_radar", label = "Radar" },
}

local TOP_OPTIONS = {
	{ id = "none", label = "None" },
	{ id = "pipeline", label = "Pipeline" },
	{ id = "fleet_table", label = "Fleet Table" },
	{ id = "chrono_river", label = "Chrono-River" },
	{ id = "agent_arena", label = "Arena" },
}

local RIGHT_OPTIONS = {
	{ id = "none", label = "None" },
	{ id = "details", label = "Details" },
	{ id = "agents", label = "Agents" },
	{ id = "worktrees", label = "Worktrees" },
	{ id = "swarm_radar", label = "Radar" },
}

local ICON_OPTIONS = { "sparkles", "layers", "layout-grid", "columns-2", "rows-2", "activity", "folder", "git-branch" }

local function option_chips(options, selected, msg_key, theme, extra_mods)
	local chips = {}
	local function add_chip(id: string, label: string)
		local on = selected == id
		table.insert(chips, ui.row {
			class = "mf-chip",
			shrink = false,
			cursor = "pointer",
			msg = { [msg_key] = id },
			style = {
				padding = { x = 7, y = 3 },
				radius = 6,
				border = "all",
				border_color = if on then theme.accent else theme.active,
				background = if on then theme.accent else theme.sidebar,
			},
			ui.text { label, size = "small", weight = if on then "semibold" else nil, style = { color = if on then theme.on_accent else theme.foreground } },
		})
	end
	for _, opt in ipairs(options) do
		add_chip(opt.id, opt.label)
	end
	for _, mod_name in ipairs(extra_mods or {}) do
		add_chip(mod_name, `{mod_name} *`)
	end
	return ui.row { scroll = "x", gap = "small", shrink = false, table.unpack(chips) }
end

local function creator_body(state, theme, custom_data)
	local user_mods = (custom_data and custom_data.user_mods) or {}
	local icon_chips = {}
	for _, ic in ipairs(ICON_OPTIONS) do
		local on = state.draft_icon == ic
		table.insert(icon_chips, ui.row {
			class = "mf-chip",
			shrink = false,
			cursor = "pointer",
			msg = { set_draft_icon = ic },
			style = {
				padding = { x = 7, y = 5 },
				radius = 6,
				border = "all",
				border_color = if on then theme.accent else theme.active,
				background = if on then theme.active else theme.sidebar,
			},
			ui.icon { ic, size = "small", style = { color = if on then theme.accent else theme.subtext } },
		})
	end

	local err_msg = state.draft_error
	if (not err_msg or err_msg == "") and custom_data and custom_data.errors and #custom_data.errors > 0 then
		err_msg = custom_data.errors[1]
	end

	return ui.column {
		gap = "small",
		style = { padding = { x = 4, y = 2 } },
		ui.text { "Name", size = "small", weight = "semibold", tone = "muted" },
		ui.input {
			id = "new-layout-name",
			value = state.draft_name,
			placeholder = "e.g. Deep Review, Ops Deck…",
			change = { set_draft_name = true },
			keys = { enter = { submit_new_layout = true }, escape = { cancel_new_layout = true } },
		},
		ui.text { "Subtitle (optional)", size = "small", weight = "semibold", tone = "muted" },
		ui.input {
			id = "new-layout-desc",
			value = state.draft_desc,
			placeholder = "Short description shown in switcher…",
			change = { set_draft_desc = true },
			keys = { enter = { submit_new_layout = true }, escape = { cancel_new_layout = true } },
		},
		ui.text { "Icon", size = "small", weight = "semibold", tone = "muted" },
		ui.row { gap = "small", scroll = "x", shrink = false, table.unpack(icon_chips) },
		ui.row {
			class = "mf-chip",
			cursor = "pointer",
			msg = { toggle_draft_use_tree = true },
			gap = "small",
			align = "center",
			tooltip = "Save your live Ctrl+Option-dragged split-tree arrangement instead of picking slots manually",
			style = { padding = { x = 7, y = 4 }, radius = 6, border = "all", border_color = if state.draft_use_tree then theme.accent else theme.active, background = if state.draft_use_tree then theme.active else theme.sidebar },
			ui.icon { if state.draft_use_tree then "circle-check" else "circle", size = "small", style = { color = if state.draft_use_tree then theme.accent else theme.subtext } },
			ui.text { "Save current ⌃⌥-dragged pane arrangement", size = "small", weight = if state.draft_use_tree then "semibold" else nil },
		},
		if not state.draft_use_tree then ui.column {
			gap = "small",
			ui.text { "Left Panel", size = "small", weight = "semibold", tone = "muted" },
			option_chips(LEFT_OPTIONS, state.draft_left, "set_draft_left", theme, user_mods),
			ui.text { "Top Deck (above chat)", size = "small", weight = "semibold", tone = "muted" },
			option_chips(TOP_OPTIONS, state.draft_top, "set_draft_top", theme, user_mods),
			ui.text { "Right Panel", size = "small", weight = "semibold", tone = "muted" },
			option_chips(RIGHT_OPTIONS, state.draft_right, "set_draft_right", theme, user_mods),
		} else false,
		ui.row {
			gap = "small",
			align = "center",
			style = { padding = { top = 2 } },
			ui.row {
				class = "mf-chip",
				cursor = "pointer",
				msg = { toggle_draft_activity = true },
				gap = "small",
				align = "center",
				style = { padding = { x = 7, y = 3 }, radius = 6, border = "all", border_color = theme.active, background = theme.sidebar },
				ui.icon { if state.draft_activity_bar then "circle-check" else "circle", size = "small", style = { color = if state.draft_activity_bar then theme.accent else theme.subtext } },
				ui.text { "Activity bar", size = "small" },
			},
			ui.row {
				class = "mf-chip",
				cursor = "pointer",
				msg = { toggle_draft_status = true },
				gap = "small",
				align = "center",
				style = { padding = { x = 7, y = 3 }, radius = 6, border = "all", border_color = theme.active, background = theme.sidebar },
				ui.icon { if state.draft_status_bar then "circle-check" else "circle", size = "small", style = { color = if state.draft_status_bar then theme.accent else theme.subtext } },
				ui.text { "Status bar", size = "small" },
			},
		},
		ui.row {
			class = "mf-chip",
			cursor = "pointer",
			msg = { toggle_draft_scaffold = true },
			gap = "small",
			align = "center",
			tooltip = "Also writes a starter Luau mod in ~/.config/sheprd/mods/",
			style = { padding = { x = 7, y = 4 }, radius = 6, border = "all", border_color = theme.active, background = theme.sidebar },
			ui.icon { if state.draft_scaffold_mod then "circle-check" else "circle", size = "small", style = { color = if state.draft_scaffold_mod then theme.accent else theme.subtext } },
			ui.text { "Also scaffold custom Luau mod", size = "small" },
		},
		if err_msg and err_msg ~= "" then ui.text { err_msg, size = "small", style = { color = theme.danger or "#dc3545" } } else false,
		ui.text {
			if custom_data and custom_data.dir then `Saved to {custom_data.dir}` else "Saved to ~/.config/sheprd/layouts",
			size = "small",
			tone = "muted",
			truncate = true,
		},
		ui.row {
			gap = "small",
			justify = "end",
			style = { padding = { top = 4 } },
			ui.row {
				class = "mf-chip",
				cursor = "pointer",
				msg = { cancel_new_layout = true },
				style = { padding = { x = 10, y = 5 }, radius = 7, border = "all", border_color = theme.active, background = theme.sidebar },
				ui.text { "Cancel", size = "small" },
			},
			ui.row {
				class = "mf-chip",
				cursor = "pointer",
				msg = { submit_new_layout = true },
				style = { padding = { x = 12, y = 5 }, radius = 7, background = theme.accent },
				ui.text { "Create & Switch", size = "small", weight = "bold", style = { color = theme.on_accent } },
			},
		},
	}
end

local function popover_content(props)
	local state = props.state
	local theme = props.theme or {}
	local custom_data = props.custom_data
	local created_seq = (custom_data and custom_data.created_seq) or 0
	local active_id = props.active_id

	local body
	if state.layout_create then
		body = creator_body(state, theme, custom_data)
	else
		local items = props.items or {}
		local rows = {}
		local showed_custom_header = false
		for _, item in ipairs(items) do
			if item.custom and not showed_custom_header then
				showed_custom_header = true
				table.insert(rows, ui.row {
					align = "center",
					gap = "small",
					shrink = false,
					style = { padding = { x = 8, top = 8, bottom = 3 }, border = "top", border_color = theme.active, margin = { top = 4 } },
					ui.text { "CUSTOM LAYOUTS", size = "small", weight = "bold", tone = "muted" },
				})
			end
			local is_active = active_id == item.id
			local explicit = state.enabled_layouts and state.enabled_layouts[item.id]
			local is_on = if explicit ~= nil then explicit == true else item.custom == true
			table.insert(rows, ui.row {
				class = "mf-layout-item",
				align = "center",
				gap = "small",
				shrink = false,
				cursor = "pointer",
				msg = if state.layout_customize then { toggle_enabled_layout = item.id, created_seq = created_seq } else { set_window_layout = item.id, created_seq = created_seq },
				style = {
					padding = { x = 8, y = 4 },
					radius = 8,
					background = if not state.layout_customize and is_active then theme.active else nil,
				},
				ui.icon {
					if state.layout_customize then (if is_on then "circle-check" else "circle") else (item.icon or "sparkles"),
					size = "small",
					style = { color = if (state.layout_customize and is_on) or is_active then theme.accent else theme.subtext },
				},
				ui.column {
					grow = true,
					gap = "none",
					ui.row {
						align = "center",
						gap = "small",
						ui.text { item.name, size = "small", weight = if is_active then "bold" else "semibold", truncate = true },
						if item.custom then ui.badge { "Custom" } else false,
					},
					ui.text { item.origin or "", size = "small", tone = "muted", truncate = true },
				},
				if state.layout_customize and item.custom and item.slug then ui.row {
					class = "mf-chip",
					shrink = false,
					cursor = "pointer",
					msg = { delete_custom_layout = item.slug, id = item.id, active_id = active_id, created_seq = created_seq },
					tooltip = `Delete custom layout "{item.name}"`,
					style = { padding = { x = 5, y = 2 }, radius = 5, border = "all", border_color = theme.active, background = theme.sidebar },
					ui.text { "Delete", size = "small", style = { color = theme.danger or "#dc3545" } },
				} elseif not state.layout_customize and is_active then ui.text { "✓", size = "small", weight = "bold", style = { color = theme.accent } } else false,
			})
		end

		local merge_on = props.merge_hosts ~= false
		body = ui.column {
			gap = "small",
			if state.layout_customize then ui.row {
				gap = "small",
				style = { padding = { x = 4 } },
				ui.row {
					class = "mf-chip",
					cursor = "pointer",
					msg = { preset_layouts = "top3", created_seq = created_seq },
					style = { padding = { x = 7, y = 3 }, radius = 6, border = "all", border_color = theme.active, background = theme.sidebar },
					ui.text { "Top 3 only", size = "small" },
				},
				ui.row {
					class = "mf-chip",
					cursor = "pointer",
					msg = { preset_layouts = "all", created_seq = created_seq },
					style = { padding = { x = 7, y = 3 }, radius = 6, border = "all", border_color = theme.active, background = theme.sidebar },
					ui.text { "Show all", size = "small" },
				},
			} else false,
			ui.column { height = 490, scroll = true, gap = "none", table.unpack(rows) },
			ui.row {
				class = "mf-layout-item",
				align = "center",
				gap = "small",
				shrink = false,
				cursor = "pointer",
				msg = { toggle_merge_hosts = true },
				to = "provider:sheprd",
				tooltip = "Combine all visible hosts and backends (Herdr 1, Herdr 2, tmux) under unique projects across all layouts",
				style = {
					padding = { x = 8, y = 5 },
					radius = 8,
					border = "top",
					border_color = theme.active,
					background = if merge_on then theme.sidebar else nil,
				},
				ui.icon {
					if merge_on then "circle-check" else "circle",
					size = "small",
					style = { color = if merge_on then theme.accent else theme.subtext },
				},
				ui.column {
					grow = true,
					gap = "none",
					ui.text { "Merge all hosts", size = "small", weight = "semibold" },
					ui.text { "Unique projects · all hosts & Herdr 1/2/tmux", size = "small", tone = "muted", truncate = true },
				},
				ui.text {
					if merge_on then "On" else "Off",
					size = "small",
					weight = "bold",
					style = { color = if merge_on then theme.accent else theme.muted },
				},
			},
			ui.row {
				align = "center",
				gap = "small",
				style = { padding = { x = 6, top = 2 } },
				ui.text { "Tip: Hold ⌃⌥ and drag any pane to swap or re-split", size = "small", tone = "muted", truncate = true },
			},
		}
	end

	local title = if state.layout_create then "New Custom Layout"
		elseif state.layout_customize then "Choose Visible Layouts"
		else "Window Layout"

	return ui.column {
		class = "mf-layout-popover",
		width = 360,
		gap = "small",
		style = { background = theme.surface, radius = 12, padding = { x = 8, y = 8 } },
		ui.row {
			align = "center",
			gap = "small",
			style = { padding = { x = 6, bottom = 4 }, border = "bottom", border_color = theme.active },
			ui.text { title, size = "small", weight = "bold" },
			ui.spacer(),
			if not state.layout_create then ui.row {
				class = "mf-chip",
				cursor = "pointer",
				msg = { open_new_layout = true, layout_id = active_id, created_seq = created_seq, root = props.current_root },
				tooltip = "Create a custom layout saved in ~/.config/sheprd/layouts/",
				style = { padding = { x = 6, y = 2 }, radius = 6, border = "all", border_color = theme.accent, background = theme.sidebar },
				ui.text { "+ New", size = "small", weight = "semibold", style = { color = theme.accent } },
			} else false,
			if not state.layout_create then ui.row {
				class = "mf-chip",
				cursor = "pointer",
				msg = { toggle_layout_customize = true },
				style = { padding = { x = 6, y = 2 }, radius = 6, border = "all", border_color = theme.active, background = theme.sidebar },
				ui.text { if state.layout_customize then "Done" else "Customize…", size = "small", weight = "semibold" },
			} else false,
			ui.row {
				class = "mf-chip",
				cursor = "pointer",
				msg = { close_layout_menu = true },
				style = { padding = { x = 6, y = 2 }, radius = 6 },
				ui.text { "×", size = "small", tone = "muted" },
			},
		},
		body,
	}
end

return component {
	title = "Sheprd Layout Switcher",
	category = "Sheprd",
	icon = "layers",
	description = "Top-right live Window Layout Switcher with Customize toggles and inline custom layout creator.",
	when = "Floating top-right control of the Moonframe window shell.",
	props = {
		["state"] = "shell state",
		["theme"] = "`app.sheprd_theme`",
		["meta"] = "active layout metadata",
		["active_id"] = "active layout id",
		["items"] = "listed layouts for current switcher/customize mode",
		["custom_data"] = "`app.sheprd_layouts`",
		["overview"] = "true while a full-canvas command center is active",
		["overview_split_open"] = "true while the command center's agent pane is open",
		["rearranged"] = "true when the current layout has unsaved Ctrl+Option-dragged pane moves",
		["current_root"] = "active split-tree root node for saving custom arrangements",
		["right"] = "right float inset in pixels",
		["header_height"] = "window header height in pixels",
		["merge_hosts"] = "true when [sidebar] merge_hosts unifies projects across all hosts",
	},
	example = {
		state = { layout_menu = false, enabled_layouts = {} },
		theme = {},
		meta = { name = "Settled Stream", icon = "layers" },
		active_id = "settled_stream",
		items = {},
		right = 12,
		header_height = 34,
	},

	build = function(props)
		local state = props.state or {}
		local theme = props.theme or {}
		local meta = props.meta or { name = "Layout", icon = "layers" }
		local active_id = props.active_id
		local created_seq = (props.custom_data and props.custom_data.created_seq) or 0
		local pill_h = math.max((props.header_height or 34) - 8, 24)
		return ui.row {
			float = { top = 4, right = props.right or 12 },
			align = "center",
			gap = "small",
			if props.rearranged then ui.row {
				class = "mf-chip",
				align = "center",
				cursor = "pointer",
				msg = { open_save_arrangement = true, layout_id = active_id, created_seq = created_seq, root = props.current_root },
				tooltip = "Save your Ctrl+Option-dragged pane arrangement as a custom layout",
				style = {
					height = pill_h,
					padding = { x = 8, y = 0 },
					radius = 7,
					border = "all",
					border_color = theme.accent,
					background = theme.surface,
				},
				ui.text { "Save Layout", size = "small", weight = "semibold", style = { color = theme.accent } },
			} else false,
			if props.rearranged then ui.row {
				class = "mf-chip",
				align = "center",
				cursor = "pointer",
				msg = { reset_layout_tree = true, layout_id = active_id, created_seq = created_seq },
				tooltip = "Reset pane positions to this layout's default",
				style = {
					height = pill_h,
					padding = { x = 7, y = 0 },
					radius = 7,
					border = "all",
					border_color = theme.active,
					background = theme.surface,
				},
				ui.text { "Reset", size = "small", tone = "muted" },
			} else false,
			if props.overview then ui.row {
				class = "mf-chip",
				align = "center",
				gap = "small",
				cursor = "pointer",
				msg = { toggle_overview_body = true, layout_id = active_id, created_seq = created_seq },
				tooltip = if props.overview_split_open then "Return to 100% full-canvas overview" else "Open resizable active agent pane",
				style = {
					height = pill_h,
					padding = { x = 8, y = 0 },
					radius = 7,
					border = "all",
					border_color = if props.overview_split_open then theme.accent else theme.active,
					background = if props.overview_split_open then theme.active else theme.surface,
				},
				ui.text { if props.overview_split_open then "⤢ Full View" else "Split Pane", size = "small", weight = "semibold" },
			} else false,
			ui.popover {
				class = "mf-layout-popover-shell",
				open = state.layout_menu == true,
				dismiss = { close_layout_menu = true },
				side = "bottom",
				align = "end",
				gap = 4,
				width = 360,
				keys = { escape = { close_layout_menu = true } },
				content = popover_content(props),
				ui.row {
					class = "mf-layout-trigger",
					align = "center",
					gap = "small",
					cursor = "pointer",
					msg = { toggle_layout_menu = true },
					tooltip = `Layout: {meta.name} — click to switch, customize, or create`,
					style = {
						height = pill_h,
						padding = { x = 8, y = 0 },
						radius = 7,
						border = "all",
						border_color = if state.layout_menu then theme.accent else theme.active,
						background = theme.surface,
					},
					ui.icon { meta.icon or "sparkles", size = "small", style = { color = theme.accent } },
					ui.text { meta.name, size = "small", weight = "semibold" },
					ui.text { "▾", size = "small", tone = "muted" },
				},
			},
		}
	end,
}
