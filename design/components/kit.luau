--!strict
-- What a phone runs a chat component with: `sheprd`, `require("@sheprd/ui")`,
-- and the checks on what `view` returns. Each app loads this chunk into a
-- sandboxed state, seals the state, runs the component's own source as
-- `main.luau`, and then calls the functions returned here. The desktop does
-- the same in Rust (`crates/sheprd-mods`), which has the last word: what it
-- draws must draw here. `fixtures/` holds the cases both are tested on.
--
-- The chunk may be called with a function giving the Unix time in seconds.
--
--   init()       runs the component's `init`; call once, after its source
--   update(msg)  returns a list of effects, as plain data
--   view()       returns the tree as plain data, or nil to draw nothing
--
-- In a tree every element is `{ type, ..., children = { ... } }` with its
-- defaults filled in, so an app draws it without checking it again.

local clock = ...

local MAX_NODES = 400
local MAX_DEPTH = 16
local MAX_TEXT = 1024
local MAX_LABEL = 120
-- Everything written in one tree: a string used many times in Luau is one
-- string, but a copy each once it leaves.
local MAX_BYTES = 512 * 1024
local MAX_EFFECTS = 16

type Map = { [string]: any }

local TONES = { "normal", "muted", "accent", "success", "warning", "danger", "attention" }
local ALIGNS = { "stretch", "start", "center", "end" }

local nodes = 0
local bytes = 0

local function fail(at: string, problem: string): never
	error(`{at}: {problem}`, 0)
end

local function text(value: any, at: string, limit: number): string
	if type(value) ~= "string" then
		fail(at, "expected a string")
	end
	if #value > limit then
		fail(at, `longer than {limit} bytes`)
	end
	if not utf8.len(value) then
		fail(at, "expected UTF-8 text")
	end
	bytes += #value
	if bytes > MAX_BYTES then
		fail(at, "the view holds too much text")
	end
	-- Each character looked at costs a step of the budget, and a control
	-- character in a long text draws as nothing.
	if #value > MAX_TEXT then
		return value
	end
	return (string.gsub(value, "[%z\1-\8\11-\31\127]", ""))
end

local function optional(value: any, at: string, limit: number): string?
	if value == nil then
		return nil
	end
	return text(value, at, limit)
end

local function number(value: any, at: string): number
	if type(value) ~= "number" or value ~= value or math.abs(value) == math.huge then
		fail(at, "expected a number")
	end
	return value
end

local function boolean(value: any, at: string): boolean
	if value ~= nil and type(value) ~= "boolean" then
		fail(at, "expected true or false")
	end
	return value == true
end

local function named(value: any, at: string, names: { string }, default: string): string
	if value == nil then
		return default
	end
	if not table.find(names, value) then
		fail(at, `expected one of {table.concat(names, ", ")}`)
	end
	return value
end

local function list(value: any, at: string, limit: number): { any }
	if value == nil then
		return {}
	end
	if type(value) ~= "table" then
		fail(at, "expected a list")
	end
	if rawlen(value) > limit then
		fail(at, `more than {limit} entries`)
	end
	local items = table.create(rawlen(value))
	for index = 1, rawlen(value) do
		items[index] = rawget(value, index)
	end
	return items
end

local function name(value: any, at: string): string?
	local found = optional(value, at, MAX_LABEL)
	if found and not string.find(found, "^[%w_-]+$") then
		fail(at, "expected a name of letters, digits, `-` or `_`")
	end
	return found
end

-- Plain data, copied: what a control sends back to `update`.
local function data(value: any, at: string): any
	local entries = 0
	local function copy(item: any, depth: number): any
		entries += 1
		if entries > 256 then
			fail(at, "more than 256 entries")
		end
		local kind = type(item)
		if kind == "nil" or kind == "boolean" or kind == "number" then
			return item
		elseif kind == "string" then
			return text(item, at, 4096)
		elseif kind ~= "table" then
			fail(at, "expected nil, a boolean, a number, a string, or a table of those")
		end
		if depth == 8 then
			fail(at, "nested more than 8 deep")
		end
		local length = rawlen(item)
		local copied: Map = {}
		for key, entry in next, item do
			if type(key) == "string" then
				if length > 0 then
					fail(at, "expected a list or a table with string keys, not both")
				end
				copied[text(key, at, 4096)] = copy(entry, depth + 1)
			elseif type(key) ~= "number" or key % 1 ~= 0 or key < 1 or key > length then
				fail(at, "expected a list or a table with string keys")
			else
				copied[key :: any] = copy(entry, depth + 1)
			end
		end
		return copied
	end
	return copy(value, 0)
end

local function https(value: any, at: string): string
	local url = text(value, at, 2048)
	if not string.find(url, "^https://") or string.find(url, "%s") then
		fail(at, "expected an https:// URL")
	end
	return url
end

local node: (value: any, at: string, depth: number) -> Map

local function all(values: { any }, at: string, depth: number): { Map }
	local drawn = table.create(#values)
	for index, value in values do
		drawn[index] = node(value, `{at}[{index}]`, depth + 1)
	end
	return drawn
end

local function children(props: any, at: string, depth: number): { Map }
	return all(list(props, at, MAX_NODES), at, depth)
end

-- What a click does here: `msg` goes to `update`, `url` opens. The app's own
-- commands are the desktop's, so a control with one draws disabled.
local function action(props: any, at: string, into: Map)
	if props.msg ~= nil then
		into.msg = data(props.msg, `{at}.msg`)
	elseif props.open_url ~= nil then
		into.url = https(props.open_url, `{at}.open_url`)
	elseif
		props.command ~= nil
		or props.inspect ~= nil
		or props.stop ~= nil
		or props.draft_greptile ~= nil
		or props.refresh_greptile ~= nil
		or props.trigger_greptile ~= nil
	then
		into.disabled = true
	end
end

local function id(props: any, at: string): string
	local found = text(props.id, `{at}.id`, MAX_LABEL)
	if not string.find(found, "%S") or string.find(found, "\n") then
		fail(`{at}.id`, "expected a non-empty single-line identifier")
	end
	return found
end

local function tone(props: any, at: string, default: string?): string
	return named(props.tone, `{at}.tone`, TONES, default or "normal")
end

local function fraction(value: any, at: string): number
	local found = number(value, at)
	if found < 0 or found > 1 then
		fail(at, "expected a number from 0 to 1")
	end
	return found
end

local function container(props: any, at: string, depth: number): Map
	local drawn: Map = {
		gap = named(props.gap, `{at}.gap`, { "none", "small", "normal", "large" }, "normal"),
		align = named(props.align, `{at}.align`, ALIGNS, "stretch"),
		id = optional(props.id, `{at}.id`, MAX_LABEL),
		label = optional(props.aria_label, `{at}.aria_label`, MAX_TEXT),
		children = children(props, at, depth),
	}
	if props.expanded ~= nil then
		drawn.expanded = boolean(props.expanded, `{at}.expanded`)
	end
	action(props, at, drawn)
	return drawn
end

local function choice(props: any, at: string): Map
	local options = list(props.options, `{at}.options`, 12)
	for index, option in options do
		options[index] = text(option, `{at}.options`, MAX_LABEL)
	end
	if #options == 0 then
		fail(`{at}.options`, "missing")
	end
	local value = optional(props.value, `{at}.value`, MAX_LABEL) or options[1]
	if not table.find(options, value) then
		fail(`{at}.value`, "expected one of `options`")
	end
	return {
		id = id(props, at),
		label = optional(props.label, `{at}.label`, MAX_LABEL),
		value = value,
		options = options,
	}
end

local function source(value: any, at: string, limit: number): string
	local found = text(value, at, limit)
	if not string.find(found, "%S") then
		fail(at, "is empty")
	end
	return found
end

-- Each element by name: its checked props, defaults filled in.
local elements: { [string]: (props: any, at: string, depth: number) -> Map } = {
	row = container,
	column = container,
	list = function(props, at, depth)
		return { children = children(props, at, depth) }
	end,
	spacer = function()
		return {}
	end,
	divider = function()
		return {}
	end,
	text = function(props, at)
		return {
			text = text(props.text, `{at}.text`, MAX_TEXT),
			tone = tone(props, at),
			size = named(props.size, `{at}.size`, { "small", "normal", "large" }, "normal"),
			weight = named(props.weight, `{at}.weight`, { "normal", "bold" }, "normal"),
			truncate = boolean(props.truncate, `{at}.truncate`),
			strike = boolean(props.strike, `{at}.strike`),
		}
	end,
	icon = function(props, at)
		return { name = name(props.name, `{at}.name`) or "", tone = tone(props, at) }
	end,
	badge = function(props, at)
		return { text = text(props.text, `{at}.text`, MAX_LABEL), tone = tone(props, at) }
	end,
	button = function(props, at)
		local drawn: Map = {
			label = optional(props.label, `{at}.label`, MAX_LABEL),
			icon = name(props.name, `{at}.name`),
			tone = tone(props, at),
			filled = boolean(props.filled, `{at}.filled`),
			disabled = boolean(props.disabled, `{at}.disabled`),
			id = optional(props.id, `{at}.id`, MAX_LABEL),
			spoken = optional(props.aria_label, `{at}.aria_label`, MAX_TEXT),
		}
		if not drawn.label and not drawn.icon then
			fail(`{at}.label`, "missing")
		end
		action(props, at, drawn)
		return drawn
	end,
	toggle = function(props, at)
		if props.msg == nil then
			fail(`{at}.msg`, "missing")
		end
		return {
			label = text(props.label, `{at}.label`, MAX_LABEL),
			on = boolean(props.on, `{at}.on`),
			msg = data(props.msg, `{at}.msg`),
			id = optional(props.id, `{at}.id`, MAX_LABEL),
		}
	end,
	link = function(props, at)
		return { label = text(props.label, `{at}.label`, MAX_LABEL), url = https(props.url, `{at}.url`) }
	end,
	progress = function(props, at)
		local drawn: Map = { tone = tone(props, at) }
		if props.value ~= nil then
			drawn.value = fraction(props.value, `{at}.value`)
		end
		return drawn
	end,
	meter = function(props, at)
		return {
			value = fraction(props.value, `{at}.value`),
			label = optional(props.label, `{at}.label`, MAX_LABEL),
			tone = tone(props, at),
		}
	end,
	tooltip = function(props, at, depth)
		local held = children(props, at, depth)
		if #held ~= 1 then
			fail(at, "expected exactly one child")
		end
		return { text = text(props.text, `{at}.text`, MAX_TEXT), children = held }
	end,
	card = function(props, at, depth)
		return {
			title = optional(props.title, `{at}.title`, MAX_LABEL),
			icon = name(props.icon, `{at}.icon`),
			look = named(props.look, `{at}.look`, { "quiet", "card", "tiles", "instrument" }, "card"),
			children = children(props, at, depth),
			footer = all(list(props.footer, `{at}.footer`, 64), `{at}.footer`, depth),
		}
	end,
	metric = function(props, at)
		local value = props.value
		if type(value) == "number" then
			value = tostring(number(value, `{at}.value`))
		end
		return {
			value = text(value, `{at}.value`, MAX_LABEL),
			label = text(props.label, `{at}.label`, MAX_LABEL),
			tone = tone(props, at),
		}
	end,
	table = function(props, at, depth)
		local columns = list(props.columns, `{at}.columns`, 8)
		if #columns == 0 then
			fail(`{at}.columns`, "missing")
		end
		for index, column in columns do
			local place = `{at}.columns[{index}]`
			if type(column) == "string" then
				column = { title = column }
			elseif type(column) ~= "table" then
				fail(place, "expected a title, or a table with a `title`")
			end
			local width = if column.width == nil then 1 else number(column.width, `{place}.width`)
			if width < 0.1 or width > 10 then
				fail(`{place}.width`, "expected a share from 0.1 to 10")
			end
			columns[index] = {
				title = optional(column.title, `{place}.title`, MAX_LABEL) or "",
				align = named(column.align, `{place}.align`, ALIGNS, "start"),
				width = width,
			}
		end
		local rows = list(props.rows, `{at}.rows`, 64)
		for index, row in rows do
			local place = `{at}.rows[{index}]`
			local cells = list(row, place, 8)
			if row == nil or #cells ~= #columns then
				fail(place, "expected as many cells as there are columns")
			end
			local drawn: Map = { cells = all(cells, place, depth) }
			if row.msg ~= nil then
				drawn.msg = data(row.msg, `{place}.msg`)
			end
			if row.selected ~= nil then
				drawn.selected = boolean(row.selected, `{place}.selected`)
			end
			rows[index] = drawn
		end
		return { columns = columns, rows = rows }
	end,
	chart = function(props, at)
		local points = list(props.points, `{at}.points`, 48)
		if #points == 0 then
			fail(`{at}.points`, "missing")
		end
		local base = tone(props, at, "accent")
		for index, point in points do
			local place = `{at}.points[{index}]`
			if type(point) ~= "table" then
				fail(place, "expected a table with a `label` and a `value`")
			end
			local value = number(point.value, `{place}.value`)
			if value < 0 then
				fail(`{place}.value`, "expected zero or more")
			end
			points[index] = {
				label = text(point.label, `{place}.label`, MAX_LABEL),
				value = value,
				tone = tone(point, place, base),
			}
		end
		return {
			kind = named(props.kind, `{at}.kind`, { "bar", "column", "line" }, "bar"),
			label = optional(props.label, `{at}.label`, MAX_LABEL),
			unit = optional(props.unit, `{at}.unit`, 16),
			tone = base,
			points = points,
		}
	end,
	diagram = function(props, at)
		return {
			language = named(props.language, `{at}.language`, { "mermaid", "dot" }, "mermaid"),
			source = source(props.source, `{at}.source`, 16 * 1024),
		}
	end,
	code = function(props, at)
		return {
			text = source(props.text, `{at}.text`, 8 * 1024),
			language = optional(props.language, `{at}.language`, 40),
		}
	end,
	input = function(props, at)
		return {
			id = id(props, at),
			label = optional(props.label, `{at}.label`, MAX_LABEL),
			value = optional(props.value, `{at}.value`, 2048),
			placeholder = optional(props.placeholder, `{at}.placeholder`, MAX_LABEL) or "",
		}
	end,
	select = choice,
	tabs = choice,
	slider = function(props, at)
		local low = if props.min == nil then 0 else number(props.min, `{at}.min`)
		local high = if props.max == nil then 100 else number(props.max, `{at}.max`)
		if low >= high then
			fail(`{at}.max`, "expected more than `min`")
		end
		local step = if props.step == nil then 1 else number(props.step, `{at}.step`)
		if step <= 0 or step > high - low then
			fail(`{at}.step`, "expected more than 0 and at most the whole range")
		end
		return {
			id = id(props, at),
			label = optional(props.label, `{at}.label`, MAX_LABEL),
			value = math.clamp(if props.value == nil then low else number(props.value, `{at}.value`), low, high),
			min = low,
			max = high,
			step = step,
		}
	end,
}

node = function(value: any, at: string, depth: number): Map
	nodes += 1
	if nodes > MAX_NODES then
		fail(at, `more than {MAX_NODES} elements`)
	end
	if depth == MAX_DEPTH then
		fail(at, `nested more than {MAX_DEPTH} deep`)
	end
	if type(value) == "string" then
		value = { type = "text", text = value }
	elseif type(value) ~= "table" then
		fail(at, "expected an element from `ui`, or a string")
	end
	local kind = rawget(value, "type")
	local build = if type(kind) == "string" then elements[kind] else nil
	if not build then
		fail(at, `no element named {tostring(kind)}`)
	end
	local drawn = (build :: any)(value, `{at}.{kind}`, depth)
	drawn.type = kind
	return drawn
end

local ui = {}
for kind in elements do
	ui[kind] = function(props: any)
		if props == nil then
			props = {}
		elseif kind == "text" and type(props) == "string" then
			props = { text = props }
		elseif type(props) ~= "table" then
			error(`ui.{kind} takes a table`, 2)
		end
		props.type = kind
		return props
	end
end
table.freeze(ui)

local spec: Map? = nil
local state: any = nil

local function effect(kind: string, fields: Map): Map
	fields.effect = kind
	return table.freeze(fields)
end

local write = log

-- Globals on purpose: the component's source finds them once sealed.
sheprd = table.freeze({
	mod = function(definition: any)
		if spec then
			error("sheprd.mod is called once", 2)
		end
		if type(definition) ~= "table" or type(definition.view) ~= "function" then
			error("sheprd.mod takes a table with a `view` function", 2)
		end
		spec = definition
	end,
	send = function(summary: any, value: any)
		return effect("send", { summary = summary, data = value })
	end,
	timer = function(after: any, msg: any)
		return effect("timer", { after = after, msg = msg })
	end,
	-- The desktop's, which a component may name but never runs.
	run = function()
		return effect("none", {})
	end,
	log = function(...)
		if write then
			write(...)
		end
	end,
	now = clock or function()
		return 0
	end,
})

-- `herdr` is the name before the Sheprd rename; components written for it,
-- and the desktop apps that still send them, keep working.
herdr = sheprd

function require(module: any)
	-- "@herdr/ui" is the name before the Sheprd rename; components written
	-- for it, and the desktop apps that still send them, keep working.
	if module ~= "@sheprd/ui" and module ~= "@herdr/ui" then
		error("require takes \"@sheprd/ui\"", 2)
	end
	return ui
end

local function defined(): Map
	return spec or error("the component must call sheprd.mod { ... }", 0)
end

local kit = {}

function kit.init()
	local init = defined().init
	if init then
		state = init()
	else
		state = {}
	end
end

function kit.update(msg: any): { Map }
	local update = defined().update
	if not update then
		return {}
	end
	local kept, effects = update(state, msg)
	if kept ~= nil then
		state = kept
	end
	bytes = 0
	local asked = {}
	for index, found in list(effects, "effects", MAX_EFFECTS) do
		local at = `effects[{index}]`
		local kind = if type(found) == "table" then found.effect else nil
		if kind == "send" then
			local summary = optional(found.summary, `{at}.summary`, 1200) or ""
			if (utf8.len(summary) or 0) > 300 then
				fail(`{at}.summary`, "expected at most 300 characters")
			end
			if not string.find(summary, "%S") and found.data == nil then
				fail(`{at}.summary`, "missing")
			end
			table.insert(asked, { effect = "send", summary = summary, data = data(found.data, `{at}.data`) })
		elseif kind == "timer" then
			local after = number(found.after, `{at}.after`)
			if after < 1 or after > 86400 then
				fail(`{at}.after`, "expected from 1 to 86400 seconds")
			end
			table.insert(asked, { effect = "timer", after = after, msg = data(found.msg, `{at}.msg`) })
		elseif kind ~= "none" then
			fail(at, "expected sheprd.send or sheprd.timer")
		end
	end
	return asked
end

function kit.view(): Map?
	nodes = 0
	bytes = 0
	-- No app state here: `app` is empty.
	local tree = defined().view(state, {})
	if tree == nil then
		return nil
	end
	return node(tree, "view", 0)
end

return kit
