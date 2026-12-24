//! The `rail_tab_write` tool: an agent writes a Luau component, like the
//! ones `show` puts in the chat, to a file in the chat's own folder with its
//! file tools, and this publishes it as a tab in the chat's right pane, or
//! as the next version of one. The source stays a file: neither the call
//! nor the conversation carries it.

use std::path::Path;

use super::{Annotations, RailHandler, Tool, ToolResult, send_command, show};
use serde_json::{Map, Value, json};
use sheprd_chat_protocol::{Command, rail, rail_tab};

pub(super) const NAME: &str = "rail_tab_write";

pub(super) fn tool(dir: Option<&Path>) -> Tool {
    let file = dir.map_or_else(
        || "the file this tool names".to_owned(),
        |dir| format!("`{}`", rail_tab::file(dir, "ID").display()),
    );
    Tool {
        name: NAME.to_owned(),
        title: Some("Open or update a tab in the right pane".to_owned()),
        description: format!(
            "Open a tab in the chat's right pane, beside the person's Context tab, holding a \
             live view: results to keep in sight, a dashboard, or a tool with sliders and \
             buttons. First write the tab's Luau to {file} (ID being the tab's `id`) with your \
             file tools: a component written exactly as for `show` (read its description), \
             with `view`, `update`, and `sheprd.send`. Then call this with the `id` and a \
             `title`. To change the tab, edit the file and call again: each change is a new \
             version. Use it when the person asks for a tab, or asks for something to see or use \
             after pressing + in the right pane (the note says so); otherwise prefer `show`. The person may close a tab: do not \
             write a closed one again unless they ask. At most {} tabs are open at once.",
            rail_tab::MAX_OPEN
        ),
        input_schema: json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string", "minLength": 1, "maxLength": 64,
                    "description": "A short name of letters, digits, `-` or `_`: the file's name without `.luau`."
                },
                "title": {
                    "type": "string", "minLength": 1, "maxLength": rail_tab::MAX_TITLE,
                    "description": "The tab's label, a few words."
                }
            },
            "required": ["id", "title"]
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

/// The id and title, once the tab's file holds a component that works, or
/// what the agent should fix.
fn checked(dir: &Path, args: &Map<String, Value>) -> Result<(String, String), String> {
    let title = title(args)?;
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| rail::valid_id(id))
        .ok_or("Give an `id` of letters, digits, `-` or `_`.")?;
    let file = rail_tab::file(dir, id);
    let source = std::fs::read_to_string(&file).map_err(|error| {
        format!(
            "Could not read `{}` ({error}): write the component there first.",
            file.display()
        )
    })?;
    if source.len() > rail_tab::MAX_SOURCE {
        return Err(format!(
            "`{}` is {} bytes; at most {} fit. Show less, or split it.",
            file.display(),
            source.len(),
            rail_tab::MAX_SOURCE
        ));
    }
    show::try_out(&source)?;
    Ok((id.to_owned(), title))
}

impl RailHandler {
    pub(super) fn write_tab(&self, args: &Map<String, Value>) -> ToolResult {
        let Some(dir) = self.tabs.as_deref() else {
            return ToolResult::error("This chat keeps no tabs.");
        };
        let (id, title) = match checked(dir, args) {
            Ok(checked) => checked,
            Err(error) => return ToolResult::error(error),
        };
        let written = format!(
            "`{id}` is in the right pane. A result the person sends from it comes back as \
             their next prompt; do not repeat it in your reply."
        );
        match send_command(&self.address, Command::WriteRailTab { id, title }) {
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

    #[test]
    fn the_tab_comes_from_its_file() -> std::io::Result<()> {
        let dir = tempfile::Builder::new().prefix("tabs").tempdir()?;
        let call = args(json!({ "id": "bench", "title": "Bench" }));
        let missing = super::checked(dir.path(), &call);
        assert!(
            missing
                .as_ref()
                .is_err_and(|error| error.contains("write the component there first")),
            "{missing:?}"
        );
        std::fs::write(
            dir.path().join("bench.luau"),
            "local ui = require(\"@sheprd/ui\")\nreturn sheprd.mod { view = function() return ui.text(\"hi\") end }",
        )?;
        assert_eq!(
            super::checked(dir.path(), &call),
            Ok(("bench".to_owned(), "Bench".to_owned()))
        );
        Ok(())
    }
}
