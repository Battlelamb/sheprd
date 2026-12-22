//! Managed local tmux terminals: chats expose the same private ACP
//! endpoints as Herdr chats, and other terminals list as tabs a phone
//! opens. Inventory discovery never attaches to a pane or revives a process.
mod arrange;
mod create;
pub(super) use create::{is_new_workspace, open_chat};
mod hold;
pub(crate) use hold::Hold;
mod pane;
pub(super) use pane::terminal_id;
mod project;

use super::{Layout, Workspace, core, layout::MAX_CHATS, sessions};
use project::project;
use sheprd_backend::Backend;
use sheprd_client::ConnectTarget;
use sheprd_session::SavedTabs;
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::watch;

const UNLISTED: &str = super::layout::TMUX_UNLISTED;
/// How often the service looks for chats to reopen. Each pass reads every
/// saved chat record once; a record whose server still runs reopens nothing.
const RECOVERY_INTERVAL: Duration = Duration::from_secs(30);

/// A tmux with no server behind it, for a hub that must not reach this
/// user's: every command fails.
#[cfg(test)]
pub(super) fn offline() -> sheprd_tmux::Tmux {
    struct Offline;
    impl sheprd_tmux::CommandHost for Offline {
        fn with_command(
            &self,
            _script: &str,
            _persistent: bool,
            _run: sheprd_tmux::CommandTask<'_>,
        ) -> Result<(), sheprd_tmux::Error> {
            Err(sheprd_tmux::Error::MissingPane)
        }
    }
    sheprd_tmux::Tmux::new(0).on_host(Offline)
}

fn preferred() -> bool {
    super::wake::settings_path()
        .is_some_and(|p| super::wake::chosen(&p) == sheprd_backend::TerminalBackend::Tmux)
}

fn scrollback() -> usize {
    super::wake::settings_path().map_or(super::wake::DEFAULT_SCROLLBACK, |p| {
        super::wake::scrollback(&p)
    })
}

pub(super) fn with_chats(
    base: watch::Receiver<Arc<Layout>>,
    target: &ConnectTarget,
    state_dir: &Path,
    sessions: Arc<sessions::Sessions>,
) -> watch::Receiver<Arc<Layout>> {
    let scope = target
        .socket_path()
        .ok()
        .map(|p| format!("local:{}", p.display()));
    let tabs = core::tabs_path(state_dir);
    let (sender, source) = watch::channel(Arc::new(Layout::default()));
    let (merged, result) = watch::channel(Arc::new(Layout::default()));
    tokio::spawn(core::merge_sources(merged, base, source));
    // Recovery is independent of inventory polling, so an unavailable agent
    // cannot delay a phone opening a different live chat. It runs again
    // while the service does, so a chat whose tmux server stopped reopens
    // with the desktop closed.
    let lifetime = sender.clone();
    tokio::spawn(async move {
        loop {
            let pass = lifetime.clone();
            if tokio::task::spawn_blocking(move || recover_chats(&pass))
                .await
                .is_err()
            {
                return;
            }
            tokio::select! {
                () = lifetime.closed() => return,
                () = tokio::time::sleep(RECOVERY_INTERVAL) => {}
            }
        }
    });
    tokio::spawn(async move {
        let backend = sheprd_tmux::Tmux::new(0);
        // Read from Git, as for Herdr 2, so a phone lists each workspace
        // under its repository beside Herdr 1's.
        let mut checkouts = core::checkouts::Checkouts::default();
        loop {
            let backend = backend.clone();
            let named = sessions.local_scopes();
            let tabs = tabs.clone();
            let scope = scope.clone();
            let mut held = std::mem::take(&mut checkouts);
            let Ok((next, held)) = tokio::task::spawn_blocking(move || {
                let mut layout = poll(&backend, &named, tabs.as_deref(), scope.as_deref());
                held.fill(&mut layout, std::time::Instant::now());
                (layout, held)
            })
            .await
            else {
                return;
            };
            checkouts = held;
            let interval = if next.connected { 2 } else { 10 };
            sender.send_if_modified(|current| {
                if **current == next {
                    return false;
                }
                *current = Arc::new(next);
                true
            });
            tokio::select! {
                () = sender.closed() => return,
                () = tokio::time::sleep(Duration::from_secs(interval)) => {}
            }
        }
    });
    result
}

/// The tmux chats and workspaces now, or an empty layout when tmux lists
/// none and is not the selected backend.
fn poll(
    backend: &sheprd_tmux::Tmux,
    named: &std::collections::BTreeMap<String, String>,
    tabs: Option<&Path>,
    scope: Option<&str>,
) -> Layout {
    let Ok(records) = backend.terminals() else {
        return Layout::default();
    };
    let selected = preferred();
    if records.is_empty() && !selected {
        return Layout::default();
    }
    let saved = tabs.and_then(core::read_tabs);
    let saved = saved.as_ref().zip(scope);
    let mut layout = project(records, saved, named);
    if selected && let Some(home) = sheprd_client::local_path::home_dir() {
        list_home(&mut layout, saved, &home);
    }
    layout
}

/// One scan of the saved chats. Each pane is claimed on its owning host
/// before exec, and only if its private chat record belongs to an older boot
/// or to a tmux server that has since stopped.
fn recover_chats(lifetime: &watch::Sender<Arc<Layout>>) {
    let Some(dir) = sheprd_chat_protocol::restore::restore_dir_with(sheprd_client::login_env::var)
    else {
        return;
    };
    let Ok(records) = std::fs::read_dir(dir.join("tmux")) else {
        return;
    };
    let backend = sheprd_tmux::Tmux::new(scrollback());
    let mut remaining = MAX_CHATS;
    for entry in records.flatten() {
        if remaining == 0 || lifetime.is_closed() {
            break;
        }
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "chat") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|stem| sheprd_backend::TerminalId::new(stem).ok())
            .filter(|id| id.is_tmux())
        else {
            continue;
        };
        match backend.recover_chat(&id) {
            Ok(Some(_)) => remaining -= 1,
            Ok(None) | Err(sheprd_tmux::Error::NameTaken) => {}
            Err(error) => tracing::warn!(%id, %error, "Could not resume a managed tmux chat"),
        }
    }
}

/// The workspaces Sheprd keeps on this host list even before they hold a
/// terminal, as Herdr 2's do, and an empty host still has somewhere to
/// start its first chat.
fn list_home(layout: &mut Layout, saved: Option<(&SavedTabs, &str)>, home: &Path) {
    let id = sheprd_session::DEFAULT_WORKSPACE;
    if layout.workspace(id).is_none() {
        let kept = saved.and_then(|(tabs, scope)| tabs.workspaces(scope).find(|w| w.id == id));
        layout.workspaces.push(Workspace {
            id: id.into(),
            cwd: kept.map_or_else(|| home.to_string_lossy().into_owned(), |w| w.cwd.clone()),
            label: kept.map_or_else(|| "Home".into(), |w| w.label.clone()),
            branch: None,
            worktree: None,
            session: None,
            chats: vec![],
            terminals: vec![],
        });
    }
    for kept in saved
        .into_iter()
        .flat_map(|(tabs, scope)| tabs.workspaces(scope))
    {
        if layout.workspace(&kept.id).is_none() {
            layout.workspaces.push(Workspace {
                id: kept.id.clone(),
                cwd: kept.cwd.clone(),
                label: kept.label.clone(),
                branch: None,
                worktree: None,
                session: None,
                chats: vec![],
                terminals: vec![],
            });
        }
    }
    layout.connected = true;
    project::BOOT.clone_into(&mut layout.boot);
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests;
