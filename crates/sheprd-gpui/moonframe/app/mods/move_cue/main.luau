-- Isolated modifier-key cue for Ctrl+Option-drag pane rearrangement.
-- Tells you when panes are ready to drag, or offers one-click Split Pane when
-- zoomed into a single full-canvas overview pane.

return mod {
	init = function(previous)
		return {
			single_pane = previous and previous.single_pane or false,
		}
	end,

	update = function(state, msg)
		if type(msg) ~= "table" then return end
		if msg.single_pane ~= nil then
			state.single_pane = msg.single_pane == true
		elseif msg.open_split then
			return state, { { to = "shell", msg = { toggle_overview_body = true } } }
		end
	end,

	view = function(state, app)
		local mods = app and app.modifiers
		if not mods or not (mods.ctrl and mods.alt) then
			return ui.row { height = 0 }
		end
		local theme = app.sheprd_theme or {}
		local is_single = state.single_pane == true
		return ui.row {
			float = { top = 4, left = 0, right = 0 },
			justify = "center",
			ui.row {
				align = "center",
				gap = "small",
				cursor = if is_single then "pointer" else nil,
				msg = if is_single then { open_split = true } else nil,
				style = {
					height = 26,
					padding = { x = 12, y = 0 },
					radius = 999,
					border = "all",
					border_color = theme.accent or "#6855e0",
					background = theme.surface or "#1c1c22",
				},
				ui.icon { "layout-grid", size = "small", style = { color = theme.accent } },
				ui.text {
					if is_single
						then "Full view (1 pane) · Click Split Pane first to rearrange with ⌃⌥-drag"
						else "⌃⌥ Drag any pane to reorder or re-split",
					size = "small",
					weight = "semibold",
				},
			},
		}
	end,
}
