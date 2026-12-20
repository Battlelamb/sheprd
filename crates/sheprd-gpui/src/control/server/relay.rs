//! Requests another program relays to the app ([`Caller::via`]), refused
//! while the switch that allows that relay is off.
//!
//! [`Caller::via`]: crate::control::protocol::Caller::via

use crate::control::protocol::{Caller, ErrorCode, Request, Response, Via, tabs::TabOp};
use crate::{SheprdWindow, i18n::fl, window::Flash};
use gpui::{App, Context};

/// The answer refusing `request`'s relay (`Caller::via`), or `None` when the
/// app serves it.
pub(super) fn refusal(request: &Request, cx: &App) -> Option<Response> {
    let via = request.via()?;
    if !via.is_valid() {
        return Some(Response::error(
            ErrorCode::InvalidRequest,
            "The relayed client name must be printable and short",
        ));
    }
    match via {
        Via::Mcp { .. } => mcp(request, cx),
        // What it may ask depends on the request: see [`lent`].
        Via::Lend { .. } => None,
    }
}

/// The answer refusing a request another computer relays through
/// `sheprd machine lend`, or `None` when the app serves it: only virtual
/// Mac work, and while lending is off only listing and releasing, so the
/// borrower learns why and can let go. Tart and other programs' VMs are
/// checked where a slot is taken, off the main thread.
pub(super) fn lent(request: &Request, cx: &App) -> Option<Response> {
    let Some(Via::Lend { .. }) = request.via() else {
        return None;
    };
    let op = match request {
        Request::Tab(call) if call.op.lendable() => &call.op,
        _ => {
            return Some(Response::error(
                ErrorCode::InvalidRequest,
                "Another computer may only ask for virtual machine work here",
            ));
        }
    };
    if matches!(op, TabOp::MachineList | TabOp::MachineRelease { .. }) || lends(cx) {
        return None;
    }
    Some(Response::error(
        ErrorCode::Unsupported,
        "This computer does not lend its virtual machines: `[machine] lend` is off in its config",
    ))
}

/// The answer refusing virtual machine work an MCP client relays while
/// `[features] mcp_machines` is off, or `None` when the app serves it. Read
/// like `mcp`: without a window the switch counts as off, except that a
/// session holding a reservation may still release it.
pub(super) fn mcp_machines(request: &Request, cx: &App) -> Option<Response> {
    let Some(Via::Mcp { .. }) = request.via() else {
        return None;
    };
    let Request::Tab(call) = request else {
        return None;
    };
    if !(call.op.lendable() || call.op.forwardable() || matches!(call.op, TabOp::MachineOn { .. }))
    {
        return None;
    }
    if releasing_own_mcp_claim(request, cx) {
        return None;
    }
    let enabled = super::main_windows(cx)
        .first()
        .and_then(|handle| handle.read(cx).ok())
        .is_some_and(|view| machines_on(&view.config.features));
    (!enabled).then(|| {
        Response::error(
            ErrorCode::Unsupported,
            "MCP virtual machine tools are off; turn on MCP virtual machine tools in Sheprd's Settings > General",
        )
    })
}

/// Whether `request` is an MCP session releasing a machine it currently
/// holds: allowed even after `[features] mcp` or `mcp_machines` is turned
/// off, so disconnect cleanup and explicit releases do not leave the
/// machine blocked for the idle 15 minutes.
#[cfg(feature = "mcp")]
fn releasing_own_mcp_claim(request: &Request, cx: &App) -> bool {
    let Request::Tab(call) = request else {
        return false;
    };
    if !matches!(
        call.caller.via,
        Some(Via::Mcp {
            session: Some(_),
            ..
        })
    ) {
        return false;
    }
    match &call.op {
        TabOp::MachineRelease { name } => {
            super::tabs::holds_machine_reservation(&call.caller, name, cx)
        }
        TabOp::MachineOn { host, request } => {
            let TabOp::MachineRelease { name } = request.as_ref() else {
                return false;
            };
            let resolved = super::main_windows(cx)
                .first()
                .and_then(|handle| handle.read(cx).ok())
                .and_then(|view| super::hosts::named(view, host).ok())
                .map(|endpoint| endpoint.id.clone());
            super::tabs::holds_remote_machine_reservation(
                &call.caller,
                host,
                resolved.as_deref(),
                name,
                cx,
            )
        }
        _ => false,
    }
}

#[cfg(not(feature = "mcp"))]
fn releasing_own_mcp_claim(_: &Request, _: &App) -> bool {
    false
}

#[cfg(feature = "mcp")]
fn machines_on(features: &crate::config::Features) -> bool {
    features.mcp_machines
}

// Without the Cargo feature every MCP request is refused already.
#[cfg(not(feature = "mcp"))]
fn machines_on(_: &crate::config::Features) -> bool {
    false
}

/// Whether `[machine] lend` is on, as the frontmost window read it; on
/// without a window, as it is by default.
pub(super) fn lends(cx: &App) -> bool {
    super::main_windows(cx)
        .first()
        .and_then(|handle| handle.read(cx).ok())
        .is_none_or(|view| view.config.machine.lend)
}

/// Says who asked, once a relayed request opened a dialog: the dialog names
/// only what it would do, and the person should know a program, not they,
/// started it. Direct requests come from the person's own terminal.
pub(super) fn announce(view: &mut SheprdWindow, caller: &Caller, cx: &mut Context<SheprdWindow>) {
    let Some(Via::Mcp { client, .. }) = &caller.via else {
        return;
    };
    let text = match client {
        Some(client) => fl!("mcp-dialog-requested", client = client.clone()),
        None => fl!("mcp-dialog-requested-unnamed"),
    };
    view.show_flash(Flash::hint(text), cx);
}

/// Every window reads the same config file, so the frontmost one's copy
/// says whether the switch is on. Without a window nothing is read and the
/// request is refused: the switch is off unless the app can see it is on,
/// except that an MCP session holding a machine reservation may still
/// release it.
#[cfg(feature = "mcp")]
fn mcp(request: &Request, cx: &App) -> Option<Response> {
    if releasing_own_mcp_claim(request, cx) {
        return None;
    }
    let enabled = super::main_windows(cx)
        .first()
        .and_then(|handle| handle.read(cx).ok())
        .map(|view| view.config.features.mcp);
    match enabled {
        Some(true) => None,
        Some(false) => Some(Response::error(
            ErrorCode::Unsupported,
            "The MCP server is off; turn on MCP server in Sheprd's Settings > General",
        )),
        None => Some(Response::error(
            ErrorCode::NoWindow,
            "Sheprd has no window open, so it cannot tell whether the MCP server is on",
        )),
    }
}

#[cfg(not(feature = "mcp"))]
fn mcp(_: &Request, _: &App) -> Option<Response> {
    Some(Response::error(
        ErrorCode::Unsupported,
        "This build of Sheprd has no MCP server",
    ))
}

#[cfg(test)]
mod tests;
