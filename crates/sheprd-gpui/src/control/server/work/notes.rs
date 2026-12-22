//! Worktree notes: listed from the app's store, read and written for the
//! caller's checkout. Notes stay in this app; nothing reaches the daemon.
use super::{super::window_for, find};
use crate::{
    control::protocol::{
        Caller, ErrorCode, MAX_MESSAGE, Response,
        work::{NoteInfo, Reply, remote::MAX_REPLY},
    },
    worktree_notes::{Checkout, Note, Notes},
};
use gpui::App;

/// The checkout a workspace's note is about, once it is a Git checkout on a
/// branch, as the note dialog requires, whether Herdr 1 or the app keeps it.
pub(super) fn checkout_of(
    endpoint: &str,
    workspace: &sheprd_session::Workspace,
) -> Option<Checkout> {
    Some(Checkout {
        endpoint: endpoint.to_owned(),
        repo_key: workspace.worktree.as_ref()?.key.clone(),
        branch: workspace
            .branch
            .clone()
            .filter(|branch| !branch.is_empty())?,
    })
}

fn info(checkout: &Checkout, text: &str) -> NoteInfo {
    NoteInfo {
        host: checkout.endpoint.clone(),
        repository: checkout.repo_key.clone(),
        branch: checkout.branch.clone(),
        text: text.to_owned(),
    }
}

impl From<&Note> for NoteInfo {
    fn from(note: &Note) -> Self {
        info(&note.checkout, &note.text)
    }
}

/// Why a workspace can have no note.
const NOTES_NEED: &str = "Notes are kept on Git checkouts with a branch";

/// Room for notes in one answer, short of the socket's message bound.
const LIST_BUDGET: usize = MAX_MESSAGE - 4096;
/// Room for notes in a remote work reply, short of its much smaller bound,
/// so a long list answers with fewer notes rather than failing outright.
const REMOTE_LIST_BUDGET: usize = MAX_REPLY - 1024;

/// The most recent notes that fit one answer: up to 512 notes of 500
/// characters, with their keys, could pass the socket's bound.
pub(super) fn list(cx: &mut App) -> Response {
    list_in(None, LIST_BUDGET, cx)
}

/// The notes of one host's checkouts, for a remote caller on that host.
pub(super) fn list_on(endpoint: &str, cx: &mut App) -> Response {
    list_in(Some(endpoint), REMOTE_LIST_BUDGET, cx)
}

fn list_in(endpoint: Option<&str>, budget: usize, cx: &mut App) -> Response {
    let all: Vec<NoteInfo> = Notes::of(cx)
        .map(|notes| {
            notes
                .recent()
                .filter(|note| endpoint.is_none_or(|endpoint| note.checkout.endpoint == endpoint))
                .map(NoteInfo::from)
                .collect()
        })
        .unwrap_or_default();
    let (notes, omitted) = within(all, budget);
    Response::Work {
        reply: Reply::Notes { notes, omitted },
    }
}

/// The leading notes whose JSON fits `budget`, and how many did not.
pub(super) fn within(all: Vec<NoteInfo>, budget: usize) -> (Vec<NoteInfo>, usize) {
    let total = all.len();
    let mut used = 0;
    let notes: Vec<_> = all
        .into_iter()
        .take_while(|note| {
            used += serde_json::to_vec(note).map_or(budget, |json| json.len() + 1);
            used <= budget
        })
        .collect();
    let omitted = total - notes.len();
    (notes, omitted)
}

/// The caller's checkout, as the window showing its workspace names it;
/// `needs` says why a workspace off a Git branch has none.
pub(super) fn caller_checkout(
    caller: &Caller,
    needs: &'static str,
    cx: &mut App,
) -> Result<Checkout, Response> {
    let handle = window_for(caller, cx)?;
    handle
        .read_with(cx, |view, _| {
            let found = find(view, caller)?;
            checkout_of(&view.endpoints[found.index].id, &found.workspace)
                .ok_or_else(|| Response::error(ErrorCode::InvalidRequest, needs))
        })
        .unwrap_or_else(|_| Err(Response::error(ErrorCode::NoWindow, "The window closed")))
}

pub(super) fn get(caller: &Caller, cx: &mut App) -> Response {
    let checkout = match caller_checkout(caller, NOTES_NEED, cx) {
        Ok(checkout) => checkout,
        Err(response) => return response,
    };
    get_at(&checkout, cx)
}

pub(super) fn get_at(checkout: &Checkout, cx: &App) -> Response {
    let note = Notes::of(cx)
        .and_then(|notes| notes.get(&checkout.endpoint, &checkout.repo_key, &checkout.branch))
        .map(|text| info(checkout, text));
    Response::Work {
        reply: Reply::Note { note },
    }
}

pub(super) fn set(caller: &Caller, text: &str, cx: &mut App) -> Response {
    let checkout = match caller_checkout(caller, NOTES_NEED, cx) {
        Ok(checkout) => checkout,
        Err(response) => return response,
    };
    set_at(checkout, text, cx)
}

pub(super) fn set_at(checkout: Checkout, text: &str, cx: &mut App) -> Response {
    let branch = checkout.branch.clone();
    let key = checkout.clone();
    Notes::update(cx, |notes| notes.set(checkout, text));
    let saved = Notes::of(cx)
        .and_then(|notes| notes.get(&key.endpoint, &key.repo_key, &key.branch))
        .is_some();
    match (saved, crate::worktree_notes::clean(text).is_empty()) {
        (true, _) => Response::done(format!("Saved the note on {branch}")),
        (false, true) => Response::done(format!("Cleared the note on {branch}")),
        (false, false) => Response::error(
            ErrorCode::InvalidRequest,
            "This checkout's repository or branch name is too long to keep a note on",
        ),
    }
}
