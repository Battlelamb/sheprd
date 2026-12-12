//! `chat switch`: inspect or switch a chat pane's ACP agent/provider and/or model.
//!
//! Mutating switches park until the target chat acknowledges the submitted
//! `CommandId`, so a rejection (such as `AgentFixed` while an initial `--load`
//! replays) is returned as an error instead of premature success.

use super::{Watches, callers_pane, in_window, not_found, socket};
use crate::control::protocol::{
    Caller, ErrorCode, Response,
    chat::{ModelChoiceInfo, Reply, SWITCH_WAIT_SECONDS, valid_model},
};
use gpui::App;
use sheprd_chat_protocol::{
    Agent, Command, CommandId, ConfigOption, OptionCategory, OptionValue, Rejection,
};
use std::time::Duration;

const SWITCH_WAIT: Duration = Duration::from_secs(SWITCH_WAIT_SECONDS);

/// Lists the chat's current ACP agent/model, available agents, and models.
pub(super) fn list(caller: &Caller, pane: Option<String>, cx: &mut App) -> Response {
    in_window(caller, cx, move |view, window, cx| {
        let Some(pane) = target_pane(caller, pane, view, window, cx) else {
            return Response::error(ErrorCode::InvalidRequest, "Name a pane with --pane");
        };
        let Some(chat) = view.chats.pane(&pane).filter(|chat| chat.available()) else {
            return not_found(format!("Pane {pane} has no chat this window can switch"));
        };
        let transcript = chat.session.transcript().clone();
        let inventory = view
            .endpoints
            .get(view.selected_endpoint)
            .and_then(|endpoint| {
                view.chats
                    .agents
                    .inventory_for(&endpoint.id, &endpoint.connection.target)
            });
        let reply = crate::chat::switch::options_reply(pane, &transcript, |other| {
            inventory
                .and_then(|inv| inv.agents.iter().find(|info| info.agent == other))
                .map(|info| crate::chat::switch::model_choices(info.model_option()))
                .unwrap_or_default()
        });
        Response::Chat { reply }
    })
}

/// Information kept while waiting for the chat's `Ack` for a submitted switch.
pub(super) struct Submitted {
    pub(super) window: crate::window::main_window::MainWindow,
    pub(super) pane_id: String,
    pub(super) target: crate::chat::Target,
    pub(super) command_id: CommandId,
    pub(super) agent: String,
    pub(super) model: Option<String>,
    /// Set when switching to a different built-in agent, used to update
    /// `last_started` and determine whether the switch ran immediately or was
    /// scheduled for turn end once the `Ack` arrives.
    pub(super) switched_to: Option<Agent>,
}

/// Validates and submits a mutating switch command without updating
/// `last_started` yet; callers park on [`poll_ack`] until the chat responds.
pub(super) fn submit(
    caller: &Caller,
    agent: Option<String>,
    model: Option<String>,
    pane: Option<String>,
    cx: &mut App,
) -> Result<Submitted, Response> {
    let target_agent = match agent {
        None => None,
        Some(name) => match name.to_ascii_lowercase().parse::<Agent>() {
            Ok(agent) => Some(agent),
            Err(_) => {
                return Err(Response::error(
                    ErrorCode::InvalidRequest,
                    format!(
                        "Unknown agent `{name}`; known agents are {}",
                        Agent::names()
                    ),
                ));
            }
        },
    };
    let model = match model {
        None => None,
        Some(model) if valid_model(&model) => Some(model.trim().to_owned()),
        Some(_) => {
            return Err(Response::error(
                ErrorCode::InvalidRequest,
                "Give a non-empty model name or id",
            ));
        }
    };
    let handle = super::super::window_for(caller, cx)?;
    let window_handle = handle.clone();
    handle
        .update(cx, move |view, window, cx| {
            let Some(pane) = target_pane(caller, pane, view, window, cx) else {
                return Err(Response::error(
                    ErrorCode::InvalidRequest,
                    "Name a pane with --pane",
                ));
            };
            let Some(chat) = view.chats.pane(&pane).filter(|chat| chat.available()) else {
                return Err(not_found(format!(
                    "Pane {pane} has no chat this window can switch"
                )));
            };
            let transcript = chat.session.transcript().clone();
            if transcript.read_only || chat.target.existing.is_some() {
                return Err(Response::error(
                    ErrorCode::Unsupported,
                    format!("Chat in {pane} is read-only and cannot switch agents or models"),
                ));
            }
            let current = transcript
                .harnesses
                .as_ref()
                .and_then(|harnesses| harnesses.current);

            let validate = |target: Agent| -> Result<(), Response> {
                let Some(harnesses) = &transcript.harnesses else {
                    return Err(Response::error(
                        ErrorCode::Unsupported,
                        format!("Chat in {pane} cannot switch ACP agents"),
                    ));
                };
                if !harnesses.available.contains(&target) {
                    let offered: Vec<&str> = harnesses.available.iter().map(|a| a.name()).collect();
                    return Err(Response::error(
                        ErrorCode::Unsupported,
                        format!(
                            "Agent `{}` is not installed where {pane} runs; available agents: {}",
                            target.name(),
                            offered.join(", ")
                        ),
                    ));
                }
                Ok(())
            };

            let target = chat.target.clone();
            let (command, agent_name, model_name, switched_to) = match (target_agent, model) {
                (Some(next_agent), model) if Some(next_agent) != current => {
                    validate(next_agent)?;
                    (
                        Command::SwitchAgent {
                            agent: next_agent,
                            model: model.clone(),
                            when_idle: true,
                        },
                        next_agent.name().to_owned(),
                        model,
                        Some(next_agent),
                    )
                }
                (agent_opt, Some(requested_model)) => {
                    if let Some(target_agent) = agent_opt {
                        validate(target_agent)?;
                    }
                    let Some(option) = transcript.option(OptionCategory::Model) else {
                        return Err(Response::error(
                            ErrorCode::Unsupported,
                            format!("The agent in {pane} exposes no selectable models"),
                        ));
                    };
                    let Some(choice) = option.find_choice(&requested_model) else {
                        let choices: Vec<ModelChoiceInfo> =
                            crate::chat::switch::model_choices(Some(option));
                        let available: Vec<&str> =
                            choices.iter().map(|choice| choice.id.as_str()).collect();
                        return Err(Response::error(
                            ErrorCode::InvalidRequest,
                            format!(
                                "Unknown model `{requested_model}` for {}; available models: {}",
                                transcript.agent,
                                available.join(", ")
                            ),
                        ));
                    };
                    let command = match agent_opt {
                        Some(target_agent) => Command::SwitchAgent {
                            agent: target_agent,
                            model: Some(choice.id.clone()),
                            when_idle: true,
                        },
                        None => Command::SetOption {
                            id: option.id.clone(),
                            value: OptionValue::Choice {
                                id: choice.id.clone(),
                            },
                        },
                    };
                    let agent_name = current
                        .map(|agent| agent.name().to_owned())
                        .unwrap_or_else(|| transcript.agent.clone());
                    (command, agent_name, Some(choice.name.clone()), None)
                }
                (Some(same_agent), None) => {
                    validate(same_agent)?;
                    let model_name = transcript
                        .option(OptionCategory::Model)
                        .map(ConfigOption::current_name);
                    (
                        Command::SwitchAgent {
                            agent: same_agent,
                            model: None,
                            when_idle: true,
                        },
                        same_agent.name().to_owned(),
                        model_name,
                        None,
                    )
                }
                (None, None) => {
                    return Err(Response::error(
                        ErrorCode::InvalidRequest,
                        "Specify an agent or --model to switch",
                    ));
                }
            };

            let command_id = view
                .chat_send_tracked(&pane, &target, command, cx)
                .map_err(|error| Response::error(ErrorCode::Failed, error.to_string()))?;
            Ok(Submitted {
                window: window_handle,
                pane_id: pane,
                target,
                command_id,
                agent: agent_name,
                model: model_name,
                switched_to,
            })
        })
        .unwrap_or_else(|_| Err(Response::error(ErrorCode::NoWindow, "The window closed")))
}

/// Checks whether the chat has acknowledged `submitted`, returning a final
/// [`Response`] once accepted, rejected, or disconnected, or `None` while still
/// waiting.
pub(super) fn poll_ack(submitted: &Submitted, cx: &mut App) -> Option<Response> {
    submitted
        .window
        .update(cx, |view, _, cx| {
            let Some(chat) = view.chats.pane_mut(&submitted.pane_id) else {
                return Some(Response::error(
                    ErrorCode::Failed,
                    "The chat disconnected before acknowledging the switch",
                ));
            };
            if chat.target != submitted.target || !chat.available() {
                return Some(Response::error(
                    ErrorCode::Failed,
                    "The chat disconnected before acknowledging the switch",
                ));
            }
            let rejected = chat.session.take_ack(submitted.command_id)?;
            if let Some(rejection) = rejected {
                return Some(Response::error(
                    rejection_code(rejection),
                    rejection.to_string(),
                ));
            }
            let scheduled = submitted.switched_to.is_some_and(|next_agent| {
                chat.session
                    .transcript()
                    .harnesses
                    .as_ref()
                    .and_then(|harnesses| harnesses.current)
                    != Some(next_agent)
            });
            if let Some(next_agent) = submitted.switched_to {
                view.chats.last_started = Some(next_agent);
                cx.notify();
            }
            Some(Response::Chat {
                reply: Reply::Switched {
                    pane_id: submitted.pane_id.clone(),
                    agent: submitted.agent.clone(),
                    model: submitted.model.clone(),
                    scheduled,
                },
            })
        })
        .unwrap_or_else(|_| Some(Response::error(ErrorCode::NoWindow, "The window closed")))
}

/// Serves `ChatOp::Switch`: read-only listings answer immediately; mutating
/// switches park on `watches` until the chat sends the matching `Ack`.
pub(super) fn serve_parked(
    caller: Caller,
    agent: Option<String>,
    model: Option<String>,
    pane: Option<String>,
    incoming: socket::Incoming,
    watches: &mut Watches,
    cx: &mut App,
) {
    if agent.is_none() && model.is_none() {
        incoming.respond(list(&caller, pane, cx));
        return;
    }
    let submitted = match submit(&caller, agent, model, pane, cx) {
        Ok(submitted) => submitted,
        Err(response) => {
            incoming.respond(response);
            return;
        }
    };
    watches.add(
        incoming,
        SWITCH_WAIT,
        move |cx| poll_ack(&submitted, cx),
        Response::error(
            ErrorCode::Timeout,
            "The chat did not acknowledge the switch in time",
        ),
        cx,
    );
}

pub(super) fn target_pane(
    caller: &Caller,
    pane: Option<String>,
    view: &crate::SheprdWindow,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<crate::SheprdWindow>,
) -> Option<String> {
    pane.or_else(|| callers_pane(caller))
        .or_else(|| view.focused_core_chat_key(window, cx))
        .or_else(|| {
            view.live
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.focused_pane_id.clone())
        })
}

fn rejection_code(rejection: Rejection) -> ErrorCode {
    match rejection {
        Rejection::Unsupported | Rejection::AgentMissing | Rejection::AgentFixed => {
            ErrorCode::Unsupported
        }
        Rejection::UnknownSetting | Rejection::UnknownMode => ErrorCode::InvalidRequest,
        Rejection::NotReady => ErrorCode::Busy,
        _ => ErrorCode::Failed,
    }
}
