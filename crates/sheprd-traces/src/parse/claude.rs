//! Claude Code's `~/.claude/projects/<cwd>/<session>.jsonl` records.
use super::{Out, Parser, field, int, string, text_of};
use crate::{
    model::EventKind,
    usage::{Speed, Tokens},
};
use serde_json::Value;

impl Parser {
    pub(super) fn claude(&mut self, record: &Value, out: &mut Out<'_>) {
        if self.meta.native_id.is_none() {
            self.meta.native_id = field(record, "sessionId");
        }
        if let Some(cwd) = field(record, "cwd") {
            self.meta.cwd = Some(cwd);
        }
        if let Some(branch) = field(record, "gitBranch").filter(|branch| branch != "HEAD") {
            self.meta.branch = Some(branch);
        }
        if let Some(version) = field(record, "version") {
            self.meta.agent_version = Some(version);
        }
        // Subagent runs share the file; they are the parent's tool call,
        // but what their replies used is still spent.
        let side = record["isSidechain"] == true || record["isMeta"] == true;
        if string(record, "type") == Some("assistant") {
            self.claude_usage(&record["message"], side, out);
        }
        if side {
            return;
        }
        match string(record, "type") {
            Some("summary" | "custom-title" | "ai-title") => {
                let title = string(record, "summary")
                    .or_else(|| string(record, "customTitle"))
                    .or_else(|| string(record, "title"));
                if let Some(title) = title {
                    self.meta.title = None;
                    self.title_from(title, out.redactor);
                }
            }
            Some("user") => self.claude_user(&record["message"], out),
            Some("assistant") => self.claude_assistant(&record["message"], out),
            _ => {}
        }
    }

    fn claude_user(&mut self, message: &Value, out: &mut Out<'_>) {
        match &message["content"] {
            Value::String(text) => {
                self.title_from(text, out.redactor);
                out.push(EventKind::User, None, text);
            }
            Value::Array(blocks) => {
                for block in blocks {
                    match string(block, "type") {
                        Some("text") => {
                            let text = string(block, "text").unwrap_or_default();
                            self.title_from(text, out.redactor);
                            out.push(EventKind::User, None, text);
                        }
                        Some("tool_result") => {
                            let kind = if block["is_error"] == true {
                                EventKind::Error
                            } else {
                                EventKind::ToolResult
                            };
                            out.push(kind, None, &text_of(&block["content"], out.redactor));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn claude_assistant(&mut self, message: &Value, out: &mut Out<'_>) {
        if let Some(model) = field(message, "model").filter(|model| model != "<synthetic>") {
            self.meta.model = Some(model);
        }
        let Some(blocks) = message["content"].as_array() else {
            return;
        };
        for block in blocks {
            match string(block, "type") {
                Some("text") => out.push(
                    EventKind::Agent,
                    None,
                    string(block, "text").unwrap_or_default(),
                ),
                Some("thinking") => out.push(
                    EventKind::Thinking,
                    None,
                    string(block, "thinking").unwrap_or_default(),
                ),
                Some("tool_use") => {
                    out.push_tool_call(string(block, "name"), &block["input"]);
                }
                _ => {}
            }
        }
    }

    /// A message's usage, once: Claude repeats it on each of its blocks.
    fn claude_usage(&mut self, message: &Value, side: bool, out: &mut Out<'_>) {
        let id = string(message, "id").map(str::to_owned);
        if id.is_some() && id == self.last_message {
            return;
        }
        self.last_message = id;
        let usage = &message["usage"];
        if !usage.is_object() {
            return;
        }
        let written = int(usage, "cache_creation_input_tokens");
        let creation = &usage["cache_creation"];
        let (five, hour) = if creation.is_object() {
            (
                int(creation, "ephemeral_5m_input_tokens"),
                int(creation, "ephemeral_1h_input_tokens"),
            )
        } else {
            (written, 0)
        };
        let tokens = Tokens {
            input: int(usage, "input_tokens"),
            cache_write_5m: five,
            cache_write_1h: hour,
            cache_read: int(usage, "cache_read_input_tokens"),
            output: int(usage, "output_tokens"),
            reasoning: int(&usage["output_tokens_details"], "thinking_tokens"),
        };
        if !side {
            self.meta.tokens_in += tokens.input + written + tokens.cache_read;
            self.meta.tokens_out += tokens.output;
        }
        let model = string(message, "model").filter(|model| *model != "<synthetic>");
        let speed = Speed::parse(string(usage, "speed").unwrap_or_default());
        out.used(model, speed, tokens);
    }
}
