//! The CLI can inspect or organize a chat and cancel a scheduled run.
//! Starting a continuation requires the paired phone's confirmation.
use super::{
    Caller, ErrorCode, Reply, Response, Watches, in_window, not_found, socket, target_pane,
};
use gpui::App;
use sheprd_chat_protocol::{
    Command,
    inbox::{Action, Edit},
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
    let submitted = handle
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
            if matches!(action, Action::MutePush | Action::UnmutePush)
                && state.push_enabled.is_none()
            {
                return Err(Response::error(
                    ErrorCode::Unsupported,
                    "This chat does not support push settings",
                ));
            }
            let edit = Edit {
                session: state.session,
                revision: state.revision,
                action,
                until_ms,
            };
            let id = view
                .chat_send_tracked(&pane, &target, Command::Inbox { edit }, cx)
                .map_err(|e| Response::error(ErrorCode::Failed, e.to_string()))?;
            Ok((pane, target, id, state.session))
        })
        .unwrap_or_else(|_| Err(Response::error(ErrorCode::NoWindow, "Window closed")));
    let (pane, target, id, session) = match submitted {
        Ok(s) => s,
        Err(e) => {
            incoming.respond(e);
            return;
        }
    };
    watches.add(
        incoming,
        std::time::Duration::from_secs(10),
        move |cx| {
            handle
                .update(cx, |view, _, _| {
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
                        .filter(|s| s.session == session)
                    else {
                        return Some(not_found("Chat changed".to_owned()));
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
