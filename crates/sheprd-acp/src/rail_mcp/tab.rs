//! The `rail_tab_write` tool: an agent opens a tab in the chat's right pane,
//! or writes the next version of one, holding a Luau component like the
//! ones `show` puts in the chat.

use super::{Annotations, RailHandler, Tool, ToolResult, send_command, show};
use serde_json::{Map, Value, json};
use sheprd_chat_protocol::{Command, rail_tab};

pub(super) const NAME: &str = "rail_tab_write";

pub(super) fn tool() -> Tool {
    Tool {
        name: NAME.to_owned(),
        title: Some("Open or update a tab in the right pane".to_owned()),
        description: format!(
            "Open a tab in the chat's right pane, beside the person's Session tab, holding a \
             live view: results to keep in sight, a dashboard, or a tool with sliders and \
             buttons. `source` is a Luau component written exactly as for `show` (read its \
             description): `view`, `update`, `sheprd.send`. Calling again with the same `id` \
             writes the tab's next version in place. Use it when the person pressed + in the \
             right pane (the note says so) or asks for a tab; otherwise prefer `show`. The \
             person may close a tab: do not write a closed one again unless they ask. At most \
             {} tabs are open at once.",
            rail_tab::MAX_OPEN
        ),
        input_schema: json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string", "minLength": 1, "maxLength": 64,
                    "description": "A short name of letters, digits, `-` or `_`; the same id writes the next version."
                },
                "title": {
                    "type": "string", "minLength": 1, "maxLength": rail_tab::MAX_TITLE,
                    "description": "The tab's label, a few words."
                },
                "source": {
                    "type": "string", "minLength": 1,
                    "description": "The component's Luau, ending in `return sheprd.mod { ... }`."
                }
            },
            "required": ["id", "title", "source"]
        }),
        annotations: Some(Annotations {
            read_only_hint: false,
            destructive_hint: false,
            idempotent_hint: true,
            open_world_hint: false,
        }),
    }
}

/// `args`' title, or what the agent should fix.
fn title(args: &Map<String, Value>) -> Result<String, String> {
    args.get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| rail_tab::valid_title(title))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "Give a `title` of one line, at most {} bytes.",
                rail_tab::MAX_TITLE
            )
        })
}

impl RailHandler {
    pub(super) fn write_tab(&self, args: &Map<String, Value>) -> ToolResult {
        let checked = title(args).and_then(|title| Ok((title, show::checked(args)?)));
        let (title, (id, source)) = match checked {
            Ok(checked) => checked,
            Err(error) => return ToolResult::error(error),
        };
        let written = format!(
            "`{id}` is in the right pane. A result the person sends from it comes back as \
             their next prompt; do not repeat it in your reply."
        );
        match send_command(&self.address, Command::WriteRailTab { id, title, source }) {
            Ok(()) => ToolResult::text(written),
            Err(error) => ToolResult::error(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};

    fn args(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    #[test]
    fn a_title_must_be_one_short_line() {
        assert_eq!(
            super::title(&args(json!({ "title": " Bench " }))),
            Ok("Bench".to_owned())
        );
        assert!(super::title(&args(json!({ "title": "a\nb" }))).is_err());
        assert!(super::title(&args(json!({ "title": "x".repeat(49) }))).is_err());
        assert!(super::title(&args(json!({}))).is_err());
    }
}
