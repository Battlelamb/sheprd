//! The `show` tool: an agent hands over a Luau component, it is tried out
//! here in the app's own sandbox, and only one that works reaches the chat.
//! What is wrong with the others goes back to the agent.
//!
//! The static musl builds, which run chats on other machines, have no Luau
//! (it is C++): there a component goes to the chat untried, and the app,
//! which runs every component in its own sandbox, shows what is wrong.

use super::{Annotations, RailHandler, Tool, ToolResult, send_command};
use serde_json::{Map, Value, json};
use sheprd_chat_protocol::{Command, rail};
#[cfg(not(target_env = "musl"))]
use sheprd_mods::MAX_COMPONENT_SOURCE;

/// `sheprd_mods::MAX_COMPONENT_SOURCE`, which this build does not link.
#[cfg(target_env = "musl")]
const MAX_COMPONENT_SOURCE: usize = 32 * 1024;

pub(super) const NAME: &str = "show";

/// What an agent needs to write a component, without reading any docs.
const INTRO: &str = "Show the person an interactive view in the chat, drawn natively in their theme: a table to pick from, a comparison, a dashboard, a chart, a plan, a form. Prefer it to a Markdown table or a list of questions when the person should look something over, choose, or answer. Use an `html` fence instead for mockups and custom drawing.";

/// What becomes of a component that fails.
#[cfg(not(target_env = "musl"))]
const TRIED: &str = "The component is tried out first. An error is returned to you and the person sees nothing: fix it and call again.";
#[cfg(target_env = "musl")]
const TRIED: &str = "The component is not tried out on this machine: the person sees its error in the chat, so check it with care.";

const GUIDE: &str = r#"Call again with the same `id` to update the view in place until the person's next prompt.

`source` is Luau. `view` returns elements; clicks go to `update`; `sheprd.send(summary, data)`, returned from `update` after a click, puts a result in the person's message box for them to send to you. It has no files, network, or app state, so write the data into the source.

Elements, each `ui.NAME { key = value, child, child }`:
- card { title, icon, look, footer = { elements }, children }: wrap the view in one. look: "card" (default), "quiet" (no frame, for something small), "tiles" (leads with big numbers), "instrument" (dense, monospaced data). Put the main button in footer. Leave look out unless one clearly suits.
- row, column { gap = "none|small|normal|large", align = "stretch|start|center|end", children }; list { children }; spacer {}; divider {}
- text { text, tone, size = "small|normal|large", weight = "bold", truncate }; badge { text, tone }; icon { name, tone }; link { label, url }; tooltip { text, child }
- metric { value, label, tone }: put several in a row
- table { columns = { "Name", { title = "Time", align = "end", width = 0.5 } }, rows = { { "cell", ui.badge {...}, msg = ..., selected = true } } }: cells are strings or elements; a row with msg is clickable, and selected = true or false gives it a check box
- chart { kind = "bar|column|line", label, unit, points = { { label, value, tone } } }
- diagram { source = "graph LR\n  a --> b", language = "mermaid|dot" }; code { text, language }
- progress { value }, meter { value, label }: value from 0 to 1
- button { label, name = "icon", msg, tone, filled, disabled }; toggle { label, on, msg }: msg is any plain value and reaches update as is
- input { id, label, value, placeholder }; select and tabs { id, label, value, options = { "A", "B" } }; slider { id, label, value, min, max, step }: these send update { id = id, value = new value }; keep it in state and pass it back as value
Tones: normal, muted, accent, success, warning, danger, attention. Icons: check, close, pull-request, git-branch, issue, chart, code, file, terminal, search, sparkles, shield, refresh, play, more.

Example:
"#;

pub(super) const EXAMPLE: &str = r##"local ui = require("@sheprd/ui")
local prs = {
  { number = "#12", title = "Faster sync", ok = true },
  { number = "#15", title = "New login", ok = false },
}
return sheprd.mod {
  init = function() return { picked = { [1] = true }, how = "Merge", note = "" } end,
  update = function(state, msg)
    if msg == "go" then
      local chosen = {}
      for index, pr in prs do
        if state.picked[index] then table.insert(chosen, pr.number) end
      end
      return state, { sheprd.send(state.how .. " " .. table.concat(chosen, ", "),
        { pull_requests = chosen, how = state.how, note = state.note }) }
    elseif type(msg) == "number" then
      state.picked[msg] = not state.picked[msg]
    else
      state[msg.id] = msg.value
    end
    return state
  end,
  view = function(state)
    local rows = {}
    for index, pr in prs do
      rows[index] = { pr.number, pr.title,
        ui.badge { text = pr.ok and "Passed" or "Failed", tone = pr.ok and "success" or "danger" },
        msg = index, selected = state.picked[index] == true }
    end
    return ui.card { title = "Ready to merge", icon = "pull-request",
      ui.table { columns = { { title = "PR", width = 0.4 }, { title = "Title", width = 2 }, "CI" }, rows = rows },
      footer = {
        ui.input { id = "note", value = state.note, placeholder = "Add a note" },
        ui.select { id = "how", value = state.how, options = { "Merge", "Squash" } },
        ui.button { label = "Use these", msg = "go", tone = "accent", filled = true },
      },
    }
  end,
}"##;

pub(super) fn tool() -> Tool {
    Tool {
        name: NAME.to_owned(),
        title: Some("Show an interactive view in the chat".to_owned()),
        description: format!("{INTRO}\n\n{TRIED} {GUIDE}{EXAMPLE}"),
        input_schema: json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string", "minLength": 1, "maxLength": 64,
                    "description": "A short name of letters, digits, `-` or `_`; the same id updates the view in place."
                },
                "source": {
                    "type": "string", "minLength": 1, "maxLength": MAX_COMPONENT_SOURCE,
                    "description": "The component's Luau, ending in `return sheprd.mod { ... }`."
                }
            },
            "required": ["id", "source"]
        }),
        annotations: Some(Annotations {
            read_only_hint: false,
            destructive_hint: false,
            idempotent_hint: true,
            open_world_hint: false,
        }),
    }
}

/// `args`' id and source, once the source has been tried out where it can be, or what the
/// agent should fix.
pub(super) fn checked(args: &Map<String, Value>) -> Result<(String, String), String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let id = text("id")
        .filter(|id| rail::valid_id(id))
        .ok_or("Give an `id` of letters, digits, `-` or `_`.")?;
    let source = text("source")
        .filter(|source| !source.trim().is_empty())
        .ok_or("Give the component's Luau as `source`.")?;
    if source.len() > MAX_COMPONENT_SOURCE {
        return Err(format!(
            "`source` is {} bytes; at most {MAX_COMPONENT_SOURCE} fit. Show less, or split it.",
            source.len()
        ));
    }
    try_out(source)?;
    Ok((id.to_owned(), source.to_owned()))
}

#[cfg(not(target_env = "musl"))]
pub(super) fn try_out(source: &str) -> Result<(), String> {
    let component = sheprd_mods::Component::check(source, std::time::SystemTime::now())
        .map_err(|fault| format!("Not shown; fix this and call again. {fault}"))?;
    if component.tree.is_none() {
        return Err("Not shown: `view` returned nil, so it draws nothing.".to_owned());
    }
    Ok(())
}

#[cfg(target_env = "musl")]
pub(super) fn try_out(_source: &str) -> Result<(), String> {
    Ok(())
}

impl RailHandler {
    pub(super) fn show(&self, args: &Map<String, Value>) -> ToolResult {
        let (id, source) = match checked(args) {
            Ok(checked) => checked,
            Err(error) => return ToolResult::error(error),
        };
        let shown = format!(
            "`{id}` is in the chat. A result the person sends comes back as their next prompt, \
             so do not repeat the view in your reply."
        );
        match send_command(&self.address, Command::ShowComponent { id, source }) {
            Ok(()) => ToolResult::text(shown),
            Err(error) => ToolResult::error(error),
        }
    }
}
