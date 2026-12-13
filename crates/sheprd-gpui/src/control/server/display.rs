//! Control-socket handler for `Request::Display` (`list`, `open`, `close`,
//! `record`, `screenshot`) for remote host displays and ADB-connected Android devices.

use super::{Watches, in_window, socket};
use crate::{
    SheprdWindow,
    chat::Route,
    control::protocol::{
        Call, ErrorCode, Response,
        display::{
            DISPLAY_WAIT_SECONDS, DisplayItem, DisplayOp, RecordAction, RecordViewer, Reply,
        },
    },
    display::{discovery, live},
};
use gpui::{App, AsyncApp};
use sheprd_chat_protocol::screen::{DisplayKind, DisplayTargetSpec};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

pub(super) fn serve(
    call: Call<DisplayOp>,
    incoming: socket::Incoming,
    watches: &mut Watches,
    cx: &mut App,
) {
    let Call { caller, op } = call;
    match op {
        DisplayOp::Device { target, pane, mode } => {
            let mut task = None;
            let response = in_window(&caller, cx, |view, _, cx| {
                let Some(local) = pane.or_else(|| caller.pane_id.clone()) else {
                    return Response::error(
                        ErrorCode::InvalidRequest,
                        "Pass --pane with the agent chat ID",
                    );
                };
                let Some(remote) = view
                    .core_terminals
                    .remote_pane_id(&local)
                    .filter(|_| view.has_live_display_pane(&local))
                else {
                    return Response::error(ErrorCode::NotFound, "Chat pane not found");
                };
                task = Some(crate::display::simulator::command(
                    target, local, remote, mode, cx,
                ));
                Response::Done {
                    message: String::new(),
                }
            });
            let Some(task) = task else {
                incoming.respond(response);
                return;
            };
            let slot = Arc::new(Mutex::new(None));
            let writer = slot.clone();
            cx.spawn(async move |_| {
                let result = task.await;
                *writer.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
            })
            .detach();
            watches.add(
                incoming,
                Duration::from_secs(DISPLAY_WAIT_SECONDS),
                move |_| slot.lock().unwrap_or_else(PoisonError::into_inner).take(),
                Response::error(
                    ErrorCode::Timeout,
                    "Device operation timed out. Check before retrying.",
                ),
                cx,
            );
        }
        DisplayOp::List { host } => {
            let resolved = in_window(&caller, cx, |view, _, _| {
                match resolve_route(view, host.as_deref()) {
                    Ok((route, label)) => Response::Done {
                        message: format!("{label}\0{}", encode_route(&route)),
                    },
                    Err(resp) => resp,
                }
            });
            let (route, label) = match extract_route_or_respond(resolved, incoming) {
                Ok(pair) => pair,
                Err(()) => return,
            };
            let (route, label, incoming) = route_and_incoming(route, label);
            let slot: Arc<Mutex<Option<Response>>> = Arc::new(Mutex::new(None));
            let writer = slot.clone();
            let bg = cx.background_executor().clone();
            cx.spawn(async move |_: &mut AsyncApp| {
                let result = bg
                    .spawn(async move { discovery::probe_blocking_list(&route) })
                    .await;
                let resp = match result {
                    Ok(list) => Response::Display {
                        reply: Reply::Displays {
                            host: label,
                            displays: list
                                .into_iter()
                                .map(|d| DisplayItem {
                                    id: d.id,
                                    kind: match d.kind {
                                        DisplayKind::HostDisplay => "host_display".into(),
                                        DisplayKind::AndroidDevice => "android_device".into(),
                                    },
                                    label: d.label,
                                    state: d.state,
                                    online: d.online,
                                    serial: d.serial,
                                    model: d.model,
                                })
                                .collect(),
                        },
                    },
                    Err(msg) => Response::error(ErrorCode::Failed, msg),
                };
                *writer.lock().unwrap_or_else(PoisonError::into_inner) = Some(resp);
            })
            .detach();
            watches.add(
                incoming,
                Duration::from_secs(DISPLAY_WAIT_SECONDS),
                move |_| slot.lock().unwrap_or_else(PoisonError::into_inner).take(),
                Response::error(ErrorCode::Timeout, "Timed out listing displays"),
                cx,
            );
        }
        DisplayOp::Open { target, pane, host } => {
            let Ok(parsed_target) = DisplayTargetSpec::parse(&target) else {
                incoming.respond(Response::error(
                    ErrorCode::InvalidRequest,
                    "Target must be `host`, `host:ID`, or `android:SERIAL`",
                ));
                return;
            };
            let caller_pane = caller.pane_id.clone();
            let resp = in_window(&caller, cx, move |view, window, cx| {
                let pane_id = pane
                    .or(caller_pane)
                    .or_else(|| view.focused_chat_pane_id(window, cx));
                let Some(pane_id) = pane_id else {
                    return Response::error(ErrorCode::NotFound, "No chat pane is focused");
                };
                let (route, _) = match resolve_route(view, host.as_deref()) {
                    Ok(pair) => pair,
                    Err(resp) => return resp,
                };
                if matches!(route, Route::Local)
                    && matches!(parsed_target, DisplayTargetSpec::Host { .. })
                {
                    return Response::error(
                        ErrorCode::InvalidRequest,
                        "Local desktop mirroring is disabled; specify `android:SERIAL` or pass `--host <remote>`",
                    );
                }
                let rkey = discovery::route_key(&route);
                if let Some(probed) = discovery::probed_displays(&rkey, cx)
                    && !live::target_present_in_inventory(&target, &probed)
                {
                    return Response::error(
                        ErrorCode::NotFound,
                        format!("Display `{target}` was not found on this host"),
                    );
                }
                view.open_chat_display_panel(&pane_id, route, target.clone(), true, cx);
                Response::Display {
                    reply: Reply::Opened {
                        pane: pane_id,
                        target,
                    },
                }
            });
            incoming.respond(resp);
        }
        DisplayOp::Close { pane } => {
            let caller_pane = caller.pane_id.clone();
            let resp = in_window(&caller, cx, move |view, window, cx| {
                let pane_id = pane
                    .or(caller_pane)
                    .or_else(|| view.focused_chat_pane_id(window, cx));
                let Some(pane_id) = pane_id else {
                    return Response::error(ErrorCode::NotFound, "No chat pane is focused");
                };
                view.close_chat_display_panel(&pane_id, cx);
                Response::Display {
                    reply: Reply::Closed { pane: pane_id },
                }
            });
            incoming.respond(resp);
        }
        DisplayOp::Record { viewer, action } => {
            let resp = record(&caller, viewer, action, cx);
            incoming.respond(resp);
        }
        DisplayOp::Screenshot {
            target,
            path,
            host,
            width,
        } => {
            let Ok(parsed_target) = DisplayTargetSpec::parse(&target) else {
                incoming.respond(Response::error(
                    ErrorCode::InvalidRequest,
                    "Target must be `host`, `host:ID`, or `android:SERIAL`",
                ));
                return;
            };
            let resolved = in_window(&caller, cx, |view, _, _| {
                match resolve_route(view, host.as_deref()) {
                    Ok((route, label)) => Response::Done {
                        message: format!("{label}\0{}", encode_route(&route)),
                    },
                    Err(resp) => resp,
                }
            });
            let (route, _label) = match extract_route_or_respond(resolved, incoming) {
                Ok(pair) => pair,
                Err(()) => return,
            };
            let (route, _, incoming) = route_and_incoming(route, _label);
            let width = width.unwrap_or(1280).clamp(160, 1920);
            let slot: Arc<Mutex<Option<Response>>> = Arc::new(Mutex::new(None));
            let writer = slot.clone();
            let bg = cx.background_executor().clone();
            cx.spawn(async move |_: &mut AsyncApp| {
                let target_label = parsed_target.as_arg();
                let out_path = PathBuf::from(&path);
                let result = bg
                    .spawn(async move {
                        let captured =
                            live::capture_one_shot(&route, &parsed_target, width, 85, None)
                                .map_err(|e| e.to_string())?;
                        let jpeg = captured
                            .jpeg
                            .ok_or_else(|| "empty screenshot payload".to_owned())?;
                        std::fs::write(&out_path, &jpeg).map_err(|e| e.to_string())?;
                        Ok::<_, String>((captured.width, captured.height, jpeg.len()))
                    })
                    .await;
                let resp = match result {
                    Ok((w, h, bytes)) => Response::Display {
                        reply: Reply::Screenshot {
                            target: target_label,
                            path,
                            width: w,
                            height: h,
                            bytes,
                        },
                    },
                    Err(msg) => Response::error(ErrorCode::Failed, msg),
                };
                *writer.lock().unwrap_or_else(PoisonError::into_inner) = Some(resp);
            })
            .detach();
            watches.add(
                incoming,
                Duration::from_secs(DISPLAY_WAIT_SECONDS),
                move |_| slot.lock().unwrap_or_else(PoisonError::into_inner).take(),
                Response::error(ErrorCode::Timeout, "Timed out capturing display screenshot"),
                cx,
            );
        }
    }
}

fn resolve_route(view: &SheprdWindow, host: Option<&str>) -> Result<(Route, String), Response> {
    if let Some(host_query) = host {
        let matched = view
            .endpoints
            .iter()
            .find(|e| e.id == host_query || e.label.eq_ignore_ascii_case(host_query));
        let Some(ep) = matched else {
            return Err(Response::error(
                ErrorCode::NotFound,
                format!("No connected host named `{host_query}`"),
            ));
        };
        let route = route_from_target(&ep.connection.target);
        return Ok((route, ep.label.clone()));
    }
    // Default to the selected endpoint in this window.
    if let Some(ep) = view.endpoints.get(view.selected_endpoint) {
        let route = route_from_target(&ep.connection.target);
        return Ok((route, ep.label.clone()));
    }
    Ok((Route::Local, "This computer".into()))
}

fn route_from_target(target: &sheprd_client::ConnectTarget) -> Route {
    match target {
        sheprd_client::ConnectTarget::Local
        | sheprd_client::ConnectTarget::Session { .. }
        | sheprd_client::ConnectTarget::Socket(_) => Route::Local,
        sheprd_client::ConnectTarget::Ssh { target, .. } => Route::Ssh(target.clone()),
        other => Route::Remote(other.clone()),
    }
}

fn encode_route(route: &Route) -> String {
    match route {
        Route::Local => "local".into(),
        Route::Ssh(host) => format!("ssh:{host}"),
        Route::Remote(target) => serde_json::to_string(target).unwrap_or_default(),
    }
}

fn decode_route(raw: &str) -> Route {
    if raw == "local" {
        return Route::Local;
    }
    if let Some(host) = raw.strip_prefix("ssh:") {
        return Route::Ssh(host.to_owned());
    }
    serde_json::from_str(raw).map_or(Route::Local, Route::Remote)
}

fn extract_route_or_respond(
    resolved: Response,
    incoming: socket::Incoming,
) -> Result<((Route, socket::Incoming), String), ()> {
    match resolved {
        Response::Done { message } => {
            let (label, encoded) = message.split_once('\0').unwrap_or((&message, "local"));
            Ok(((decode_route(encoded), incoming), label.to_owned()))
        }
        error_resp => {
            incoming.respond(error_resp);
            Err(())
        }
    }
}

fn route_and_incoming(
    pair: (Route, socket::Incoming),
    label: String,
) -> (Route, String, socket::Incoming) {
    (pair.0, label, pair.1)
}

fn record(
    caller: &crate::control::protocol::Caller,
    viewer: RecordViewer,
    action: RecordAction,
    cx: &mut App,
) -> Response {
    in_window(caller, cx, |view, window, cx| {
        let (viewer, recorder) = match viewer {
            RecordViewer::Chat { pane, machine } => {
                let Some(pane) = pane
                    .or_else(|| caller.pane_id.clone())
                    .or_else(|| view.focused_chat_pane_id(window, cx))
                else {
                    return Response::error(ErrorCode::NotFound, "No chat pane is focused");
                };
                if action == RecordAction::Start && !view.on_screen_chat_panes(cx).contains(&pane) {
                    return Response::error(
                        ErrorCode::NotFound,
                        "The requested chat is not visible",
                    );
                }
                let recorder = if machine {
                    view.machine_recorder(&pane, cx)
                } else {
                    view.display_recorder(&pane, cx)
                };
                (
                    RecordViewer::Chat {
                        pane: Some(pane),
                        machine,
                    },
                    recorder,
                )
            }
            RecordViewer::Tab { id } => (viewer, view.tab_recorder(id.into(), action, cx)),
        };
        let Some(recorder) = recorder else {
            return Response::error(
                ErrorCode::NotFound,
                "No matching stream viewer in this window",
            );
        };
        match recorder.request(action, cx) {
            Ok(status) => Response::Display {
                reply: Reply::Recording { viewer, status },
            },
            Err(error) => Response::error(ErrorCode::Failed, error.to_string()),
        }
    })
}

#[cfg(test)]
mod tests;
