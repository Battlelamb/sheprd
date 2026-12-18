//! The CLI can inspect or organize a chat and cancel a scheduled run.
//! Starting a continuation requires the paired phone's confirmation.
use super::{
    Caller, ErrorCode, Reply, Response, Watches, in_window, not_found, socket, target_pane,
};
use crate::{control::protocol::chat::PUSH_APPROVAL_SECONDS, i18n::fl, notifications::safe_text};
use gpui::{App, PromptButton, PromptLevel};
use sheprd_chat_protocol::{
    Command,
    inbox::{Action, Edit},
};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

pub(super) fn read(caller: &Caller, pane: Option<String>, cx: &mut App) -> Response {
    in_window(caller, cx, |view, window, cx| {
        let Some(pane_id) = target_pane(caller, pane, view, window, cx) else {
            return Response::error(ErrorCode::InvalidRequest, "Name a pane with --pane");
        };
        let Some(chat) = view.chats.pane(&pane_id).filter(|c| c.available()) else {
            return not_found("Chat unavailable".to_owned());
        };
        match chat.session.transcript().inbox {
            Some(state) => Response::Chat {
                reply: Reply::Inbox { pane_id, state },
            },
            None => Response::error(ErrorCode::Unsupported, "This chat has no inbox"),
        }
    })
}

pub(super) fn edit(
    caller: &Caller,
    pane: Option<String>,
    action: Action,
    until_ms: Option<u64>,
    incoming: socket::Incoming,
    watches: &mut Watches,
    cx: &mut App,
) {
    if !matches!(
        action,
        Action::Settle
            | Action::Snooze
            | Action::Wake
            | Action::Undo
            | Action::Cancel
            | Action::MutePush
            | Action::UnmutePush
            | Action::RequestFailover(_)
    ) || (action == Action::Snooze) != until_ms.is_some()
    {
        incoming.respond(Response::error(
            ErrorCode::InvalidRequest,
            "Invalid inbox operation",
        ));
        return;
    }
    let handle = match super::super::window_for(caller, cx) {
        Ok(handle) => handle,
        Err(e) => {
            incoming.respond(e);
            return;
        }
    };
    let prepared = handle
        .update(cx, |view, window, cx| {
            let pane = target_pane(caller, pane, view, window, cx).ok_or_else(|| {
                Response::error(ErrorCode::InvalidRequest, "Name a pane with --pane")
            })?;
            let chat = view
                .chats
                .pane(&pane)
                .filter(|c| c.available())
                .ok_or_else(|| not_found("Chat unavailable".to_owned()))?;
            if chat.session.transcript().read_only || chat.target.existing.is_some() {
                return Err(Response::error(ErrorCode::Unsupported, "Read-only chat"));
            }
            let target = chat.target.clone();
            let state =
                chat.session.transcript().inbox.ok_or_else(|| {
                    Response::error(ErrorCode::Unsupported, "This chat has no inbox")
                })?;
            let approval = push_approval(
                action,
                state,
                &chat.session.transcript().agent,
                &pane,
                window,
                cx,
            )?;
            let edit = Edit {
                session: state.session,
                revision: state.revision,
                action,
                until_ms,
            };
            Ok((pane, target, edit, approval))
        })
        .unwrap_or_else(|_| Err(Response::error(ErrorCode::NoWindow, "Window closed")));
    let (pane, target, edit, approval) = match prepared {
        Ok(s) => s,
        Err(e) => {
            incoming.respond(e);
            return;
        }
    };
    let mut submitted = None;
    let wait = if approval.is_some() {
        PUSH_APPROVAL_SECONDS
    } else {
        0
    };
    watches.add(
        incoming,
        Duration::from_secs(wait + 10),
        move |cx| {
            handle
                .update(cx, |view, _, cx| {
                    let Some(chat) = view
                        .chats
                        .pane_mut(&pane)
                        .filter(|c| c.target == target && c.available())
                    else {
                        return Some(not_found("Chat disconnected".to_owned()));
                    };
                    let Some(state) = chat
                        .session
                        .transcript()
                        .inbox
                        .filter(|s| s.session == edit.session)
                    else {
                        return Some(not_found("Chat changed".to_owned()));
                    };
                    let Some(id) = submitted else {
                        if !state.accepts(edit) || chat.session.transcript().read_only {
                            return Some(not_found("Chat changed".to_owned()));
                        }
                        if let Some(request) = &approval
                            && let Err(error) = request.check(Instant::now())?
                        {
                            return Some(error);
                        }
                        // Only a live watch may dispatch. A late answer after the
                        // caller disconnects or the session changes has no effect.
                        match view.chat_send_tracked(&pane, &target, Command::Inbox { edit }, cx) {
                            Ok(id) => submitted = Some(id),
                            Err(e) => {
                                return Some(Response::error(ErrorCode::Failed, e.to_string()));
                            }
                        }
                        return None;
                    };
                    Some(match chat.session.take_ack(id)? {
                        Some(reason) => Response::error(ErrorCode::Failed, reason.to_string()),
                        None => Response::Chat {
                            reply: Reply::Inbox {
                                pane_id: pane.clone(),
                                state,
                            },
                        },
                    })
                })
                .unwrap_or_else(|_| Some(Response::error(ErrorCode::NoWindow, "Window closed")))
        },
        Response::error(ErrorCode::Timeout, "Inbox change unconfirmed"),
        cx,
    )
}

// Native sheets can outlive their socket requests. Never queue up more
// prompts behind a sheet that the person hasn't dismissed yet.
#[derive(Default)]
struct PendingPrompt(Weak<Cell<Option<bool>>>);
impl gpui::Global for PendingPrompt {}

struct Approval {
    decision: Rc<Cell<Option<bool>>>,
    deadline: Instant,
}

impl Approval {
    fn check(&self, now: Instant) -> Option<Result<(), Response>> {
        if now >= self.deadline {
            return Some(Err(Response::error(
                ErrorCode::Timeout,
                "Push approval expired",
            )));
        }
        Some(if self.decision.get()? {
            Ok(())
        } else {
            Err(Response::error(ErrorCode::Failed, "Push change declined"))
        })
    }
}

// Caller pane IDs are routing hints supplied by clients. Even a request
// claiming the target as its own pane needs the person's approval.
fn push_approval(
    action: Action,
    state: sheprd_chat_protocol::inbox::State,
    agent: &str,
    pane: &str,
    window: &mut gpui::Window,
    cx: &mut App,
) -> Result<Option<Approval>, Response> {
    if !action.changes_push() {
        return Ok(None);
    }
    if state.push_enabled.is_none() {
        return Err(Response::error(
            ErrorCode::Unsupported,
            "This chat does not support push settings",
        ));
    }
    if window.has_active_prompt() || cx.default_global::<PendingPrompt>().0.upgrade().is_some() {
        return Err(Response::error(ErrorCode::WindowBusy, "A dialog is open"));
    }
    let label = if action == Action::MutePush {
        fl!("chat-settings-mute-push")
    } else {
        fl!("chat-settings-unmute-push")
    };
    let detail = fl!(
        "chat-push-approval-detail",
        agent = safe_text(agent, 48),
        pane = safe_text(pane, 96),
    );
    let answer = window.prompt(
        PromptLevel::Warning,
        &fl!("chat-push-approval"),
        Some(&detail),
        &[
            PromptButton::cancel(fl!("chat-push-cancel")),
            PromptButton::new(label),
        ],
        cx,
    );

    let decision = Rc::new(Cell::new(None));
    cx.default_global::<PendingPrompt>().0 = Rc::downgrade(&decision);
    let response = decision.clone();
    cx.spawn(async move |_| response.set(Some(answer.await == Ok(1))))
        .detach();
    Ok(Some(Approval {
        decision,
        deadline: Instant::now() + Duration::from_secs(PUSH_APPROVAL_SECONDS),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidebar::layout_tests::fixture_window;
    use sheprd_chat_protocol::inbox::State;

    #[gpui::test]
    fn push_changes_require_a_timely_explicit_yes(cx: &mut gpui::TestAppContext) {
        let (_view, cx) = cx.add_window_view(fixture_window);
        for (action, button, late, approved) in [
            (Action::MutePush, fl!("chat-push-cancel"), false, false),
            (
                Action::MutePush,
                fl!("chat-settings-mute-push"),
                true,
                false,
            ),
            (
                Action::MutePush,
                fl!("chat-settings-mute-push"),
                false,
                true,
            ),
            (
                Action::UnmutePush,
                fl!("chat-settings-unmute-push"),
                false,
                true,
            ),
        ] {
            let Ok(Some(request)) = cx.update(|window, cx| {
                push_approval(action, State::new(), "Agent", "p1", window, cx)
            }) else {
                panic!("push changes must ask for approval")
            };
            assert!(request.check(Instant::now()).is_none());
            assert!(cx.update(|window, cx| {
                push_approval(action, State::new(), "Other", "p2", window, cx).is_err()
            }));
            assert!(cx.has_pending_prompt());
            cx.simulate_prompt_answer(&button);
            cx.run_until_parked();
            let delay = if late { PUSH_APPROVAL_SECONDS } else { 0 };
            let result = request.check(Instant::now() + Duration::from_secs(delay));
            assert_eq!(result.map(|r| r.is_ok()), Some(approved));
        }
    }
}
