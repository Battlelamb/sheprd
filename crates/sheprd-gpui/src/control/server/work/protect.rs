//! Protecting the caller's checkout from merged cleanup. Like notes, the
//! mark stays in this app, keyed by endpoint, repository, and branch.
use super::notes::caller_checkout;
use crate::{
    control::protocol::{
        Caller, ErrorCode, Response,
        work::{ProtectInfo, Reply},
    },
    worktree_notes::{Checkout, Notes},
};
use gpui::App;

fn reply(checkout: &Checkout, cx: &App) -> Response {
    let protected = Notes::of(cx).is_some_and(|notes| {
        notes.is_protected(&checkout.endpoint, &checkout.repo_key, &checkout.branch)
    });
    Response::Work {
        reply: Reply::Protect {
            protect: ProtectInfo {
                host: checkout.endpoint.clone(),
                repository: checkout.repo_key.clone(),
                branch: checkout.branch.clone(),
                protected,
            },
        },
    }
}

pub(super) fn status(caller: &Caller, cx: &mut App) -> Response {
    match caller_checkout(caller, PROTECT_NEEDS, cx) {
        Ok(checkout) => reply(&checkout, cx),
        Err(response) => response,
    }
}

pub(super) fn status_at(checkout: &Checkout, cx: &App) -> Response {
    reply(checkout, cx)
}

pub(super) fn set(caller: &Caller, protected: bool, cx: &mut App) -> Response {
    match caller_checkout(caller, PROTECT_NEEDS, cx) {
        Ok(checkout) => set_at(checkout, protected, cx),
        Err(response) => response,
    }
}

pub(super) fn set_at(checkout: Checkout, protected: bool, cx: &mut App) -> Response {
    Notes::update(cx, |notes| notes.set_protected(checkout.clone(), protected));
    let saved = Notes::of(cx).is_some_and(|notes| {
        notes.is_protected(&checkout.endpoint, &checkout.repo_key, &checkout.branch)
    });
    if saved != protected {
        return Response::error(
            ErrorCode::InvalidRequest,
            "This checkout cannot be protected: its repository or branch name is too long, or 512 checkouts already are",
        );
    }
    reply(&checkout, cx)
}

/// Why a workspace cannot be protected.
pub(super) const PROTECT_NEEDS: &str = "Only a Git checkout on a branch can be protected";
