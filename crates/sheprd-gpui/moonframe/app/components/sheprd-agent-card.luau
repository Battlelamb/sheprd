-- An agent card of the Agents panel, drawn as the Android app draws its
-- agent rows: no border, a tinted card, a slim status bar at the leading
-- edge, and an unread dot at the trailing edge. The selected card comes
-- forward on the editor's background with a soft shadow.

type Props = {
	look: string?,
	pos: string?,
	selected: boolean?,
	unread: boolean?,
	rail: string?,
	theme: any,
	msg: any?,
	to: any?,
	context: any?,
}

local LIFT_SHADOW = "0 1px 2px #0000000f, 0 3px 10px #00000014"

-- The card's outer padding and its style in `look`. `pos` places it in its
-- section, which only the grouped look uses, joining a section's cards into
-- one rounded block.
local function frame(look: string, selected: boolean, pos: string, theme: any)
	local shadow = if selected then LIFT_SHADOW else nil
	if look == "flat" then
		return { x = 0, y = 0 }, {
			background = if selected then theme.background else nil,
			shadow = shadow,
			border = "bottom",
			border_color = theme.active,
			padding = { left = 10, right = 14, y = 9 },
		}
	end
	local wrap: any, radius: any, pad_y = { x = 8, y = 3 }, 12, 8
	if look == "compact" then
		wrap, radius, pad_y = { x = 8, y = 2 }, 10, 5
	elseif look == "grouped" then
		local first = pos == "single" or pos == "first"
		local last = pos == "single" or pos == "last"
		local top = if first then 12 else 4
		local bottom = if last then 12 else 4
		wrap = { x = 8, top = if first then 3 else 1, bottom = if last then 3 else 1 }
		radius = { top, top, bottom, bottom }
	end
	local fill = if theme.foreground then `{theme.foreground}0d` else nil
	return wrap, {
		background = if selected then theme.background else fill,
		shadow = shadow,
		radius = radius,
		padding = { left = 6, right = 10, y = pad_y },
	}
end

return component {
	title = "Sheprd Agent Card",
	category = "Sheprd",
	icon = "rows-2",
	description = "An agent of the Agents panel as the Android app draws it: a borderless tinted card with a status bar at its leading edge and an unread dot at its trailing edge; the selected card lifts on the editor's background.",
	when = "For each agent of the Agents panel, with its title, preview and details as children.",
	props = {
		["look"] = "\"cards\", \"grouped\", \"compact\" or \"flat\", from the sidebar layout",
		["pos"] = "\"single\", \"first\", \"middle\" or \"last\" in its section, for the grouped look",
		["selected"] = "whether it is the focused agent",
		["unread"] = "whether it has news the person has not read",
		["rail"] = "the status bar's color; none leaves its room empty",
		["theme"] = "`app.sheprd_theme`, for the colors",
		["msg"] = "what a click sends",
		["to"] = "where the click goes",
		["context"] = "what a right click sends, to open a menu",
	},
	example = { look = "cards", selected = true, unread = true, rail = "#d39a0b", theme = {} },

	build = function(props: Props)
		local theme = props.theme or {}
		local wrap, style = frame(props.look or "flat", props.selected == true, props.pos or "single", theme)
		style.gap = 9
		-- No `gap` prop: one would override the style's gap, even "none".
		local row: any = {
			class = "mf-agent-card",
			grow = true,
			align = "stretch",
			msg = props.msg,
			to = props.to,
			context = props.context,
			style = style,
			ui.row { width = 3, shrink = false, style = { radius = 2, background = props.rail, margin = { y = 2 } } },
		}
		for _, child in ipairs(props :: any) do
			table.insert(row, child)
		end
		table.insert(row, ui.column {
			width = 6,
			shrink = false,
			justify = "center",
			if props.unread then
				ui.row { width = 6, height = 6, shrink = false, style = { radius = 3, background = theme.unread or theme.accent } }
			else false,
		})
		return ui.column { grow = true, gap = "none", style = { padding = wrap }, ui.row(row) }
	end,
}
