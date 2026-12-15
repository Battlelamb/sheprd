//! The chats the person started lately on this host: a new chat's first
//! note lists them, since chats started close together are often one piece
//! of work, and its own first prompt joins them for the next chat.
//!
//! Like memory, this only helps: a file that cannot be opened, read, or
//! written leaves the chat without it.
use sheprd_memory::{
    Checkout,
    recent::{Place, Recent},
};
use std::{path::Path, time::SystemTime};

/// How far back a new chat looks, in seconds.
const WINDOW: i64 = 6 * 60 * 60;
/// The most starts a note lists.
const LISTED: usize = 8;
/// Prompts shorter than this, in characters, are not kept.
const MIN_PROMPT: usize = 10;

#[derive(Debug)]
pub(crate) struct Starts {
    recent: Recent,
    folder: String,
    /// The repository's name, or the folder's outside one.
    name: String,
    checkout: Option<Checkout>,
    /// Whether this chat may still record its start: only a new chat, once.
    recording: bool,
}

impl Starts {
    /// The host's recent starts, for a chat in `cwd`, in the checkout of
    /// `recall` when there is one, which records its start when `new`;
    /// `None` when they cannot be opened. Opening drops expired starts.
    pub(crate) fn open(cwd: &Path, recall: Option<&super::Recall>, new: bool) -> Option<Self> {
        let mut recent = Recent::open(&sheprd_memory::recent::recent_path()?).ok()?;
        let _ = recent.prune(now());
        let checkout = recall.map(|recall| recall.checkout().clone());
        Some(Self::with(recent, cwd, checkout, new))
    }

    pub(crate) fn with(recent: Recent, cwd: &Path, checkout: Option<Checkout>, new: bool) -> Self {
        let named = checkout
            .as_ref()
            .and_then(|checkout| checkout.common_dir.parent())
            .unwrap_or(cwd);
        Self {
            recent,
            folder: cwd.display().to_string(),
            name: named.file_name().map_or_else(
                || named.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            checkout,
            recording: new,
        }
    }

    /// One line per start within the window, newest first, or `None`.
    /// Chats started in the same worktree folder are marked `[same worktree]`.
    pub(crate) fn lines(&self, now: i64) -> Option<String> {
        let found = self.recent.since(now - WINDOW, LISTED).ok()?;
        let my_root = worktree_root(&self.folder);
        let lines: Vec<String> = found
            .iter()
            .map(|start| {
                let mut line = start.line(now);
                if same_worktree(&my_root, &start.folder) {
                    line.push_str(" [same worktree]");
                }
                line
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// Keeps `prompt` as this chat's start, unless the chat was continued
    /// or already recorded one, or `prompt` is too short to say anything or
    /// is a command.
    pub(crate) fn record(&mut self, prompt: &str, now: i64) {
        if !std::mem::take(&mut self.recording) {
            return;
        }
        let prompt = prompt.trim();
        if prompt.chars().count() < MIN_PROMPT || prompt.starts_with('/') {
            return;
        }
        let branch = self.checkout.as_ref().and_then(Checkout::branch);
        let place = Place {
            folder: &self.folder,
            name: &self.name,
            branch: branch.as_deref(),
        };
        let _ = self.recent.record(&place, prompt, now);
    }
}

/// Unix seconds now.
pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

fn normalize_folder(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    if replaced == "/" {
        replaced
    } else {
        replaced.trim_end_matches('/').to_owned()
    }
}

fn worktree_root(folder: &str) -> String {
    let path = Path::new(folder);
    let mut cursor = Some(path);
    while let Some(current) = cursor {
        if current.join(".git").exists() {
            return normalize_folder(&current.display().to_string());
        }
        cursor = current.parent();
    }
    normalize_folder(folder)
}

fn same_worktree(my_root: &str, other_folder: &str) -> bool {
    if my_root.is_empty() {
        return false;
    }
    let other = normalize_folder(other_folder);
    if other.is_empty() {
        return false;
    }
    other == my_root
        || other
            .strip_prefix(my_root)
            .is_some_and(|rest| rest.starts_with('/'))
        || my_root
            .strip_prefix(&other)
            .is_some_and(|rest| rest.starts_with('/'))
}
