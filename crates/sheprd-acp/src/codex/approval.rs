//! Codex's approval requests as ACP permission requests, and the answers
//! back.

use acp::v1 as wire;
use serde_json::{Value, json};
use sheprd_chat_protocol::{Question, QuestionOption};

use crate::harness::{Out, out};

/// A question waiting for its answer: what each option tells Codex.
#[derive(Debug)]
pub(super) struct Ask {
    /// Codex's request id, answered with the reply.
    request: Value,
    /// A standalone approval has no Codex item/completed to close its card.
    standalone: Option<String>,
    choices: Vec<(String, Value)>,
    /// What a dropped question tells Codex.
    dropped: Value,
    /// A question a client may show whole and answer itself, and the id
    /// Codex gave it.
    shown: Option<(Question, String)>,
}

/// The tool call and options to offer for a server request, and the
/// question that keeps them; `None` for a request this program does not
/// answer.
pub(super) fn ask(
    method: &str,
    request: Value,
    params: &Value,
) -> Option<(wire::ToolCallUpdate, Vec<wire::PermissionOption>, Ask)> {
    let field = |key: &str| params.get(key).and_then(Value::as_str);
    let mut standalone = None;
    let reason = field("reason").map(str::to_owned);
    let decision = |decision: &str| json!({"decision": decision});
    // Titles say what the request does; Codex's own reason only follows,
    // so it cannot pass a request off as something else.
    let because = |content: &mut Vec<wire::ToolCallContent>| {
        if let Some(reason) = &reason {
            content.push(out::text(&format!("Codex says: {reason}")));
        }
    };
    let mut content = Vec::new();
    let mut shown = None;
    let (title, options, dropped) = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            let title = match (method, field("command")) {
                (_, Some(command)) => {
                    content.push(out::text(command));
                    because(&mut content);
                    out::command_title(command)
                }
                // The call already shows the change's diff, which content
                // here would replace.
                ("item/fileChange/requestApproval", None) => match field("grantRoot") {
                    Some(root) => format!("Codex asks to write under {root}"),
                    None => "Codex asks to apply its changes".to_owned(),
                },
                _ => {
                    because(&mut content);
                    "Codex asks to run a command".to_owned()
                }
            };
            let options = vec![
                choice(
                    "accept",
                    "Yes",
                    wire::PermissionOptionKind::AllowOnce,
                    decision("accept"),
                ),
                choice(
                    "session",
                    "Yes, for this session",
                    wire::PermissionOptionKind::AllowAlways,
                    decision("acceptForSession"),
                ),
                choice(
                    "decline",
                    "No",
                    wire::PermissionOptionKind::RejectOnce,
                    decision("decline"),
                ),
            ];
            (title, options, decision("cancel"))
        }
        "item/permissions/requestApproval" => {
            let requested = params.get("permissions").cloned().unwrap_or(Value::Null);
            let grant = |scope: &str| json!({"permissions": requested, "scope": scope});
            // More access than one call takes is a person's call.
            let options = vec![
                manual(
                    "turn",
                    "Yes, for this turn",
                    wire::PermissionOptionKind::AllowOnce,
                    grant("turn"),
                ),
                manual(
                    "session",
                    "Yes, for this session",
                    wire::PermissionOptionKind::AllowAlways,
                    grant("session"),
                ),
                choice(
                    "decline",
                    "No",
                    wire::PermissionOptionKind::RejectOnce,
                    json!({"permissions": {}, "scope": "turn"}),
                ),
            ];
            let refused = json!({"permissions": {}, "scope": "turn"});
            content.push(out::text(&access(&requested)));
            because(&mut content);
            ("Codex asks for more access".to_owned(), options, refused)
        }
        "mcpServer/elicitation/request" => {
            standalone = Some(format!("codex-mcp-approval-{request}"));
            mcp_tool(params, &mut content)?
        }
        "item/tool/requestUserInput" => {
            shown = shown_question(params);
            question(params)?
        }
        _ => return None,
    };
    let call = standalone
        .clone()
        .unwrap_or_else(|| field("itemId").unwrap_or("approval").to_owned());
    let (options, choices) = options.into_iter().unzip();
    let mut fields = wire::ToolCallUpdateFields::new().title(Some(title));
    if !content.is_empty() {
        fields = fields.content(Some(content));
    }
    Some((
        wire::ToolCallUpdate::new(call, fields),
        options,
        Ask {
            request,
            standalone,
            choices,
            dropped,
            shown,
        },
    ))
}

impl Ask {
    /// Standalone MCP confirmations always wait for a person. Mark the
    /// request so clients still see which choices grant lasting access.
    pub(super) fn meta(&self) -> Option<wire::Meta> {
        let mut meta = wire::Meta::new();
        if self.standalone.is_some() {
            meta.insert(out::MANUAL.to_owned(), Value::Bool(true));
            return Some(meta);
        }
        let (question, _) = self.shown.as_ref()?;
        meta.insert(
            out::QUESTION.to_owned(),
            serde_json::to_value(question).ok()?,
        );
        Some(meta)
    }

    /// Codex's reply to answers a client gave the question in its own words.
    fn answered(&self, result: &Result<Value, wire::Error>) -> Option<Value> {
        let (_, id) = self.shown.as_ref()?;
        let response = serde_json::from_value::<wire::RequestPermissionResponse>(
            result.as_ref().ok()?.clone(),
        )
        .ok()?;
        let wire::RequestPermissionOutcome::Selected(selected) = response.outcome else {
            return None;
        };
        if selected.option_id.0.as_ref() != out::ANSWERS {
            return None;
        }
        let answers: Vec<&str> = selected
            .meta
            .as_ref()?
            .get(out::ANSWERS)?
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        (!answers.is_empty()).then(|| json!({"answers": {id: {"answers": answers}}}))
    }

    /// Answer Codex and finish the standalone question, if any. The tool
    /// itself reports its result separately.
    pub(super) fn answer(self, session: &str, result: &Result<Value, wire::Error>) -> Vec<Out> {
        let answered = self.answered(result);
        let reply = answered
            .or_else(|| {
                let id = out::selected(result)?;
                self.choices
                    .into_iter()
                    .find(|(known, _)| *known == id)
                    .map(|(_, reply)| reply)
            })
            .unwrap_or(self.dropped);
        let mut outs = vec![Out::Harness(json!({"id": self.request, "result": reply}))];
        if let Some(call) = self.standalone {
            let fields =
                wire::ToolCallUpdateFields::new().status(Some(wire::ToolCallStatus::Completed));
            outs.push(out::update(
                session,
                wire::SessionUpdate::ToolCallUpdate(wire::ToolCallUpdate::new(call, fields)),
            ));
        }
        outs
    }
}

/// Codex marks its own tool confirmations with this discriminator. Other
/// elicitations can require form data, sign-in, or a different kind of grant.
fn mcp_tool(
    params: &Value,
    content: &mut Vec<wire::ToolCallContent>,
) -> Option<(String, Vec<Offered>, Value)> {
    fn name(value: &Value) -> Option<&str> {
        value.as_str().filter(|name| {
            !name.trim().is_empty() && name.len() <= 160 && !name.chars().any(char::is_control)
        })
    }

    let meta = params.get("_meta")?;
    let schema = params.get("requestedSchema")?;
    if params.get("mode")? != "form"
        || meta.get("codex_approval_kind")? != "mcp_tool_call"
        || meta
            .get("codex_requires_user_input")
            .is_some_and(|flag| flag.as_bool() != Some(false))
        || schema.get("type")? != "object"
        || !schema.get("properties")?.as_object()?.is_empty()
        || schema.get("required").is_some_and(|required| {
            !required.is_null() && !required.as_array().is_some_and(Vec::is_empty)
        })
    {
        return None;
    }
    let server = name(params.get("serverName")?)?;
    let tool = name(meta.get("tool_name")?)?;
    let message = params.get("message")?.as_str()?.trim();
    let title =
        if message.is_empty() || message.len() > 400 || message.chars().any(char::is_control) {
            if !message.is_empty() {
                content.push(out::text(&super::items::bounded_text(message)));
            }
            format!("Allow MCP tool {tool} on {server}?")
        } else {
            content.push(out::text(&format!("MCP tool {tool} on {server}")));
            message.to_owned()
        };
    // Prefer the parameters Codex prepared for display to raw arguments.
    if let Some(args) = meta
        .get("tool_params_display")
        .filter(|args| args.as_array().is_some_and(|fields| !fields.is_empty()))
        .or_else(|| meta.get("tool_params").filter(|args| !args.is_null()))
    {
        content.push(out::text(&compact(args)));
    }
    let mut options = vec![choice(
        "accept",
        "Allow once",
        wire::PermissionOptionKind::AllowOnce,
        json!({"action": "accept", "content": {}}),
    )];
    // Codex advertises a single scope or a list. Only return the one
    // selected for this request. Codex owns the grant and its lifetime.
    for (scope, label) in [
        ("session", "Allow for this session"),
        ("always", "Always allow"),
    ] {
        let persist = &meta["persist"];
        if persist == scope
            || persist
                .as_array()
                .is_some_and(|values| values.iter().any(|value| value == scope))
        {
            options.push(choice(
                scope,
                label,
                wire::PermissionOptionKind::AllowAlways,
                json!({"action": "accept", "content": {}, "_meta": {"persist": scope}}),
            ));
        }
    }
    options.push(choice(
        "decline",
        "Decline",
        wire::PermissionOptionKind::RejectOnce,
        json!({"action": "decline"}),
    ));
    Some((title, options, json!({"action": "cancel"})))
}

/// What an extra-access request grants, as the user reads it.
fn access(requested: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(network) = requested
        .get("network")
        .filter(|network| !network.is_null())
    {
        lines.push(format!("Network: {}", compact(network)));
    }
    if let Some(files) = requested.get("fileSystem").filter(|files| !files.is_null()) {
        lines.push(format!("Files: {}", compact(files)));
    }
    if lines.is_empty() {
        lines.push(format!("Access: {}", compact(requested)));
    }
    lines.join("\n")
}

/// A value as one bounded line of JSON.
fn compact(value: &Value) -> String {
    const MAX: usize = 2000;
    let mut text = value.to_string();
    if text.len() > MAX {
        let mut cut = MAX;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push('…');
    }
    text
}

type Offered = (wire::PermissionOption, (String, Value));

fn choice(id: &str, name: &str, kind: wire::PermissionOptionKind, reply: Value) -> Offered {
    (
        wire::PermissionOption::new(id.to_owned(), name, kind),
        (id.to_owned(), reply),
    )
}

/// A choice only a person may make; see [`out::manual`].
fn manual(id: &str, name: &str, kind: wire::PermissionOptionKind, reply: Value) -> Offered {
    let (option, reply) = choice(id, name, kind, reply);
    (out::manual(option), reply)
}

/// One question with choices, as clients show it; None for several, none
/// to choose from, or a secret.
fn shown_question(params: &Value) -> Option<(Question, String)> {
    let [only] = params.get("questions")?.as_array()?.as_slice() else {
        return None;
    };
    if only.get("isSecret") == Some(&Value::Bool(true)) {
        return None;
    }
    let field =
        |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let options: Vec<QuestionOption> = only
        .get("options")?
        .as_array()?
        .iter()
        .filter_map(|option| {
            Some(QuestionOption {
                description: field(option, "description"),
                label: field(option, "label")?,
            })
        })
        .collect();
    if options.is_empty() {
        return None;
    }
    let question = Question {
        file_token: None,
        header: field(only, "header"),
        multiple: false,
        options,
        text: field(only, "question")?,
    };
    Some((question, field(only, "id")?))
}

/// One question with choices becomes the options; anything else is left to
/// the chat, answered with nothing.
fn question(params: &Value) -> Option<(String, Vec<Offered>, Value)> {
    let unanswered = json!({"answers": {}});
    let questions = params.get("questions")?.as_array()?;
    let [only] = questions.as_slice() else {
        let options = vec![choice(
            "decline",
            "Answer in the chat",
            wire::PermissionOptionKind::RejectOnce,
            unanswered.clone(),
        )];
        return Some(("Codex has questions".to_owned(), options, unanswered));
    };
    let id = only.get("id")?.as_str()?;
    let asked = only
        .get("question")
        .and_then(Value::as_str)
        .unwrap_or("Codex asks");
    let mut options: Vec<Offered> = only
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| option.get("label").and_then(Value::as_str))
        .enumerate()
        .map(|(index, label)| {
            manual(
                &format!("answer-{index}"),
                label,
                wire::PermissionOptionKind::AllowOnce,
                json!({"answers": {id: {"answers": [label]}}}),
            )
        })
        .collect();
    options.push(choice(
        "decline",
        "Answer in the chat",
        wire::PermissionOptionKind::RejectOnce,
        unanswered.clone(),
    ));
    Some((asked.to_owned(), options, unanswered))
}
