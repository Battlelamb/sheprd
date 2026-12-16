//! Pi's (and omp's) `~/.pi/agent/sessions/--<cwd>--/<time>_<id>.jsonl`
//! entries. Entries form a tree through `parentId`; every branch is kept,
//! since each was work the agent did. System messages (the prompt and tool
//! loadout) are not events.
use super::{Out, Parser, field, int, string, text_of};
use crate::{
    model::EventKind,
    usage::{Speed, Tokens},
};
use serde_json::Value;

impl Parser {
    pub(super) fn pi(&mut self, record: &Value, out: &mut Out<'_>) {
        match string(record, "type") {
            Some("session") => {
                self.meta.native_id = field(record, "id").or(self.meta.native_id.take());
                if let Some(cwd) = field(record, "cwd") {
                    self.meta.cwd = Some(cwd);
                }
            }
            Some("session_info") => {
                if let Some(name) = string(record, "name") {
                    self.meta.title = None;
                    self.title_from(name, out.redactor);
                }
            }
            Some("model_change") => {
                if let Some(model) = field(record, "modelId") {
                    self.meta.model = Some(model);
                }
            }
            // Model work outside assistant messages still counts.
            Some("usage" | "compaction" | "branch_summary") => {
                self.pi_usage(&record["usage"], None, out);
            }
            Some("message") => self.pi_message(&record["message"], out),
            _ => {}
        }
    }

    fn pi_message(&mut self, message: &Value, out: &mut Out<'_>) {
        match string(message, "role") {
            Some("user") => {
                let text = text_of(&message["content"], out.redactor);
                self.title_from(&text, out.redactor);
                out.push(EventKind::User, None, &text);
            }
            Some("assistant") => {
                if let Some(model) = field(message, "model") {
                    self.meta.model = Some(model);
                }
                self.pi_usage(&message["usage"], string(message, "model"), out);
                for block in message["content"].as_array().into_iter().flatten() {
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
                        Some("toolCall") => {
                            out.push_tool_call(string(block, "name"), &block["arguments"]);
                        }
                        _ => {}
                    }
                }
                if string(message, "stopReason") == Some("error") {
                    let error = string(message, "errorMessage").unwrap_or("The model failed");
                    out.push(EventKind::Error, None, error);
                }
            }
            Some("toolResult") => {
                self.pi_usage(&message["usage"], None, out);
                let kind = if message["isError"] == true {
                    EventKind::Error
                } else {
                    EventKind::ToolResult
                };
                out.push(
                    kind,
                    string(message, "toolName"),
                    &text_of(&message["content"], out.redactor),
                );
            }
            _ => {}
        }
    }

    fn pi_usage(&mut self, usage: &Value, model: Option<&str>, out: &mut Out<'_>) {
        if !usage.is_object() {
            return;
        }
        let tokens = Tokens {
            input: int(usage, "input"),
            cache_write_5m: int(usage, "cacheWrite"),
            cache_write_1h: 0,
            cache_read: int(usage, "cacheRead"),
            output: int(usage, "output"),
            reasoning: 0,
        };
        self.meta.tokens_in += tokens.input + tokens.cache_write_5m + tokens.cache_read;
        self.meta.tokens_out += tokens.output;
        let model = model.map(str::to_owned).or_else(|| self.meta.model.clone());
        out.used(model.as_deref(), Speed::Standard, tokens);
    }
}
