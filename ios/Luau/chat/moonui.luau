--!strict
-- Draws a chat component with MoonUI: turns what `design/components/kit.luau`
-- checked into MoonKit's elements, and what their controls send back into the
-- component's own messages. Runs after the kit, as the second chunk of the
-- dialect (`SheprdRemote/Luau/ChatComponent.swift`).

local kit = ...

-- MoonKit's own globals, which a component has no use for.
local ui, mod, send = ui, mod, send
for _, name in { "ui", "mod", "send", "style", "use", "component", "log" } do
	_G[name] = nil
end

type Map = { [string]: any }

-- The desktop's icon names as MoonKit has them.
local ICONS: { [string]: string } = {
	brain = "brain", bell = "bell", check = "check", code = "code", coffee = "coffee", copy = "copy", cpu = "cpu",
	download = "download", file = "file", github = "github", gitlab = "gitlab", globe = "globe", keyboard = "keyboard",
	link = "link", lock = "lock", mic = "mic", pause = "pause", pencil = "pencil", play = "play", plug = "plug",
	plus = "plus", search = "search", settings = "settings", shield = "shield", sparkles = "sparkles", star = "star",
	terminal = "terminal", trash = "trash", user = "user", ["git-branch"] = "git-branch", ["bell-off"] = "bell-off",
	["arrow-left"] = "arrow-left", ["arrow-right"] = "arrow-right", ["arrow-up"] = "arrow-up",
	["chevron-down"] = "chevron-down", ["chevron-left"] = "chevron-left", ["chevron-right"] = "chevron-right",
	["chevron-up"] = "chevron-up",
	["pull-request"] = "git-pull-request", automations = "timer", chart = "chart-column", chat = "message-square",
	close = "x", computer = "monitor", devices = "laptop", error = "circle-alert", external = "external-link",
	issue = "circle-dot", library = "book-open", more = "ellipsis", note = "file-text", pass = "circle-check",
	phone = "iphone", pulse = "activity", refresh = "refresh-cw", sessions = "layers", split = "columns-2",
	["star-full"] = "star-fill", stop = "circle-stop", theme = "palette", waveform = "activity", hand = "circle-pause",
	zoom = "zoom-in",
}

local function icon(name: string?): string?
	return name and (ICONS[name] or "circle-dashed") or nil
end

local COLORS = { muted = "secondary" }

-- A tone as a color of the app's stylesheet; nil leaves the text's own.
local function color(tone: string): string?
	if tone == "normal" then
		return nil
	end
	return COLORS[tone] or tone
end

-- What a tap sends: the component's own message, or a page to open.
local function tap(element: Map): any
	if element.url then
		return { open = element.url }
	elseif element.msg ~= nil then
		return { msg = element.msg }
	end
	return nil
end

-- A control whose messages are `{ id, value }`: MoonUI adds the value.
local function change(element: Map): Map
	return { id = element.id }
end

local draw: (element: Map, along: string) -> any

local function all(elements: { Map }?, along: string): { any }
	local drawn = {}
	for index, element in elements or {} do
		drawn[index] = draw(element, along)
	end
	return drawn
end

-- `props` with `children` as its list.
local function with(props: Map, children: { any }): any
	table.move(children, 1, #children, 1, props :: any)
	return props
end

local function labelled(element: Map, control: any): any
	if not element.label then
		return control
	end
	return ui.column { gap = 4, grow = "x", ui.text { text = element.label, size = "small", color = "secondary" }, control }
end

-- A segmented control fits a few short words; the rest goes in a menu.
local function segmented(options: { string }): boolean
	local length = 0
	for _, option in options do
		length += utf8.len(option) or #option
	end
	return #options <= 4 and length <= 32
end

local SIZES = { small = "small", normal = "normal", large = "title" }
local GROWS = { input = true, slider = true, progress = true, meter = true, table = true, chart = true, card = true,
	code = true, diagram = true, metric = true, tabs = true }

local elements: { [string]: (element: Map, along: string) -> any } = {
	row = function(element)
		local metrics = 0
		for _, child in element.children or {} do
			if child.type == "metric" then
				metrics += 1
			end
		end
		local children = all(element.children, "row")
		-- Numbers side by side, two to a line once there are four.
		if metrics > 3 and metrics == #children then
			return ui.grid(with({ columns = 2, gap = element.gap }, children))
		end
		return ui.row(with({
			gap = element.gap,
			align = if element.align == "stretch" then "center" else element.align,
			grow = "x",
			msg = tap(element),
			id = element.id,
		}, children))
	end,
	column = function(element)
		return ui.column(with({
			gap = element.gap,
			align = element.align,
			grow = "x",
			msg = tap(element),
			id = element.id,
		}, all(element.children, "column")))
	end,
	list = function(element)
		local rows = {}
		for index, child in all(element.children, "column") do
			if index > 1 then
				table.insert(rows, ui.divider {})
			end
			table.insert(rows, child)
		end
		return ui.column(with({ gap = 6, grow = "x" }, rows))
	end,
	spacer = function()
		return ui.spacer {}
	end,
	divider = function()
		return ui.divider {}
	end,
	text = function(element)
		return ui.text {
			text = element.text,
			color = color(element.tone),
			size = SIZES[element.size],
			weight = if element.weight == "bold" then "semibold" else nil,
			truncate = element.truncate or nil,
			strike = element.strike or nil,
		}
	end,
	icon = function(element)
		return ui.icon { name = icon(element.name), color = color(element.tone) }
	end,
	badge = function(element)
		local tint = color(element.tone) or "secondary"
		return ui.badge {
			text = element.text,
			size = "small",
			weight = "semibold",
			color = tint,
			background = `{tint}/15`,
			radius = 6,
			padding = { x = 7, y = 2 },
		}
	end,
	button = function(element)
		return ui.button {
			label = element.label,
			icon = icon(element.icon),
			spoken = element.spoken or element.label or element.icon,
			variant = if element.filled then "primary" else "bordered",
			tint = color(element.tone),
			disabled = element.disabled or nil,
			msg = tap(element),
			id = element.id,
		}
	end,
	toggle = function(element)
		return ui.toggle { label = element.label, value = element.on, change = { msg = element.msg }, id = element.id }
	end,
	link = function(element)
		return ui.link { text = element.label, url = element.url, color = "accent" }
	end,
	progress = function(element)
		return ui.progress { value = element.value, tint = color(element.tone) }
	end,
	meter = function(element)
		local share = ui.text { text = `{math.round(element.value * 100)}%`, size = "small", color = "secondary", digits = true }
		return ui.column { gap = 4, grow = "x",
			ui.row { grow = "x", ui.text { text = element.label or "", size = "small" }, ui.spacer {}, share },
			ui.progress { value = element.value, tint = color(element.tone) },
		}
	end,
	tooltip = function(element, along)
		local child = draw(element.children[1], along)
		child.tooltip = element.text
		return child
	end,
	card = function(element)
		return ui.card(with({
			title = element.title,
			icon = icon(element.icon),
			look = element.look,
			footer = if element.footer and #element.footer > 0 then all(element.footer, "footer") else nil,
		}, all(element.children, "column")))
	end,
	metric = function(element)
		return ui.metric { value = element.value, label = element.label, tone = element.tone, color = color(element.tone) }
	end,
	table = function(element)
		local rows = {}
		for index, row in element.rows do
			rows[index] = { cells = all(row.cells, "cell"), selected = row.selected, msg = tap(row) }
		end
		return ui.table { columns = element.columns, rows = rows }
	end,
	chart = function(element)
		for _, point in element.points do
			point.tone = color(point.tone) or "secondary"
		end
		return ui.chart { kind = element.kind, label = element.label, unit = element.unit, points = element.points,
			tone = color(element.tone) or "secondary" }
	end,
	-- No renderer for these here: the source, under its language.
	diagram = function(element)
		return ui.code { text = element.source, language = element.language }
	end,
	code = function(element)
		return ui.code { text = element.text, language = element.language }
	end,
	input = function(element)
		return labelled(element, ui.input {
			value = element.value,
			placeholder = element.placeholder,
			change = change(element),
			id = element.id,
			grow = "x",
		})
	end,
	select = function(element)
		return labelled(element, ui.picker {
			label = element.label or element.value,
			label_hidden = true,
			variant = "menu",
			value = element.value,
			options = element.options,
			change = change(element),
			id = element.id,
		})
	end,
	tabs = function(element)
		return labelled(element, ui.picker {
			label = element.label or element.value,
			label_hidden = true,
			variant = if segmented(element.options) then "segmented" else "menu",
			value = element.value,
			options = element.options,
			change = change(element),
			id = element.id,
		})
	end,
	slider = function(element)
		local value = string.format("%.10g", element.value)
		return ui.column { gap = 4, grow = "x",
			ui.row { grow = "x",
				ui.text { text = element.label or "", size = "small", color = "secondary" },
				ui.spacer {},
				ui.text { text = value, size = "small", weight = "semibold", digits = true },
			},
			ui.slider { value = element.value, min = element.min, max = element.max, step = element.step,
				change = change(element), id = element.id },
		}
	end,
}

draw = function(element: Map, along: string): any
	local drawn = elements[element.type](element, along)
	if along == "row" and GROWS[element.type] and drawn.grow == nil then
		drawn.grow = "x"
	end
	return drawn
end

-- Called with what the component's `main.luau` returned, which is nothing:
-- it declared itself through `sheprd.mod`.
return function()
	kit.init()
	return mod {
		view = function()
			local tree = kit.view()
			return if tree then draw(tree, "column") else ui.column {}
		end,
		update = function(_, event)
			if event.open then
				return nil, { send "app:open" { url = event.open } }
			end
			local msg = event.msg
			if event.id ~= nil then
				msg = { id = event.id, value = event.value }
			end
			local sends = {}
			for index, effect in kit.update(msg) do
				sends[index] = send(`app:{effect.effect}`)(effect)
			end
			return nil, sends
		end,
	}
end
