//! Linked worktrees left alone for a week fold into one "N older" row at the
//! end of their repository's group, so a repository with many idle worktrees
//! stays short. The row starts folded; opening it lists them again, still
//! dimmed as dormant. Only this client's view changes, never the daemon's.

use sheprd_session::Workspace;
use std::collections::HashSet;

/// Prefix of the key, in the same per-device set as folded repositories, that
/// marks a repository's older worktrees as shown. Present means open, so the
/// row starts folded without seeding the set.
const SHOWN_PREFIX: &str = "older-shown:";

/// Fewer dormant worktrees than this stay where they are: one row folded
/// behind one row saves nothing.
pub(super) const MIN_FOLDED: usize = 2;

/// One visible row from `visible_workspace_rows`: `(index, depth, group)`.
pub(super) type Entry = (usize, u8, Option<String>);

/// The "N older" row of one repository group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OlderFold {
    /// Where the row sits: before the entry at this position of
    /// [`Folded::entries`], or after the last when it equals their length.
    pub(super) before: usize,
    /// The key [`SheprdWindow::toggle_repository`](crate::SheprdWindow)
    /// flips to open or fold it.
    pub(super) key: String,
    /// How many dormant worktrees it holds.
    pub(super) count: usize,
    /// The depth of the worktrees it holds, so it lines up with them.
    pub(super) depth: u8,
    /// Whether its worktrees are listed under it.
    pub(super) shown: bool,
}

/// Visible rows with dormant worktrees moved behind their group's fold.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Folded {
    pub(super) entries: Vec<Entry>,
    pub(super) folds: Vec<OlderFold>,
}

/// The key that marks `repository`'s older worktrees as shown.
pub(super) fn shown_key(repository: &str) -> String {
    format!("{SHOWN_PREFIX}{repository}")
}

/// Moves each repository group's dormant linked worktrees to the end of the
/// group, behind an [`OlderFold`], when there are at least [`MIN_FOLDED`].
/// `dormant` answers for a workspace index; `collapsed` is the device's fold
/// set, which also holds [`shown_key`]s.
pub(super) fn fold(
    entries: Vec<Entry>,
    workspaces: &[Workspace],
    dormant: impl Fn(usize) -> bool,
    collapsed: &HashSet<String>,
) -> Folded {
    let mut folded = Folded::default();
    // The open group: its repository key, its parent's depth, and its
    // members so far.
    let mut group: Option<(String, u8, Vec<Entry>)> = None;
    for entry in entries {
        if let Some((_, depth, members)) = group.as_mut()
            && entry.1 > *depth
        {
            members.push(entry);
            continue;
        }
        if let Some(open) = group.take() {
            flush(open, workspaces, &dormant, collapsed, &mut folded);
        }
        // A folder hub's key folds the hub, not a repository; its own
        // linked worktrees stay as they are.
        if let Some(key) = entry.2.as_ref().filter(|key| !key.starts_with("folder:")) {
            group = Some((key.clone(), entry.1, Vec::new()));
        }
        folded.entries.push(entry);
    }
    if let Some(open) = group {
        flush(open, workspaces, &dormant, collapsed, &mut folded);
    }
    folded
}

fn flush(
    (key, depth, members): (String, u8, Vec<Entry>),
    workspaces: &[Workspace],
    dormant: &impl Fn(usize) -> bool,
    collapsed: &HashSet<String>,
    folded: &mut Folded,
) {
    // A shared checkout and its nested spaces must never be split by
    // activity on just one row. Keep these groups visible together.
    let shared: HashSet<_> = members
        .windows(2)
        .filter(|pair| pair[1].1 > depth + 1)
        .map(|pair| pair[0].0)
        .collect();
    let older = |entry: &Entry| {
        if entry.1 > depth + 1 || shared.contains(&entry.0) {
            return false;
        }
        workspaces[entry.0]
            .worktree
            .as_ref()
            .is_some_and(|tree| tree.linked && tree.key == key)
            && dormant(entry.0)
    };
    let count = members.iter().filter(|entry| older(entry)).count();
    if count < MIN_FOLDED {
        folded.entries.extend(members);
        return;
    }
    let (old, recent): (Vec<_>, Vec<_>) = members.into_iter().partition(older);
    folded.entries.extend(recent);
    let shown_key = shown_key(&key);
    let shown = collapsed.contains(&shown_key);
    folded.folds.push(OlderFold {
        before: folded.entries.len(),
        key: shown_key,
        count,
        depth: old.first().map_or(1, |entry| entry.1),
        shown,
    });
    if shown {
        folded.entries.extend(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheprd_client::protocol::AgentStatus;
    use sheprd_session::{Keeper, Worktree};

    fn plain(id: &str) -> Workspace {
        Workspace {
            ahead_behind: None,
            branch: None,
            cwd: format!("/code/{id}"),
            custom_label: false,
            id: id.into(),
            keeper: Keeper::Herdr1,
            label: id.into(),
            status: AgentStatus::Idle,
            tabs: Vec::new(),
            tokens: Vec::new(),
            worktree: None,
        }
    }

    fn workspace(id: &str, linked: bool) -> Workspace {
        Workspace {
            worktree: Some(Worktree {
                key: "repo".into(),
                label: "repo".into(),
                linked,
            }),
            ..plain(id)
        }
    }

    /// main, then worktrees a..e, then an unrelated top-level row.
    fn fixture() -> (Vec<Workspace>, Vec<Entry>) {
        let mut rows = vec![workspace("main", false)];
        rows.extend(["a", "b", "c", "d"].map(|id| workspace(id, true)));
        rows.push(plain("other"));
        let entries = vec![
            (0, 0, Some("repo".into())),
            (1, 1, None),
            (2, 1, None),
            (3, 1, None),
            (4, 1, None),
            (5, 0, None),
        ];
        (rows, entries)
    }

    fn ids(rows: &[Workspace], folded: &Folded) -> Vec<String> {
        folded
            .entries
            .iter()
            .map(|entry| rows[entry.0].id.clone())
            .collect()
    }

    #[test]
    fn dormant_worktrees_fold_behind_one_row_at_the_groups_end() {
        let (rows, entries) = fixture();
        let folded = fold(entries, &rows, |i| i == 1 || i == 3, &HashSet::new());
        assert_eq!(ids(&rows, &folded), ["main", "b", "d", "other"]);
        assert_eq!(
            folded.folds,
            [OlderFold {
                before: 3,
                key: "older-shown:repo".into(),
                count: 2,
                depth: 1,
                shown: false,
            }]
        );
    }

    #[test]
    fn opening_the_fold_lists_them_after_the_recent_ones() {
        let (rows, entries) = fixture();
        let shown = HashSet::from([shown_key("repo")]);
        let folded = fold(entries, &rows, |i| i == 1 || i == 3, &shown);
        assert_eq!(ids(&rows, &folded), ["main", "b", "d", "a", "c", "other"]);
        assert_eq!(folded.folds[0].before, 3);
        assert!(folded.folds[0].shown);
    }

    #[test]
    fn a_lone_dormant_worktree_stays_in_place() {
        let (rows, entries) = fixture();
        let folded = fold(entries, &rows, |i| i == 2, &HashSet::new());
        assert_eq!(ids(&rows, &folded), ["main", "a", "b", "c", "d", "other"]);
        assert!(folded.folds.is_empty());
    }

    #[test]
    fn the_main_checkout_and_rows_outside_a_group_never_fold() {
        let (rows, entries) = fixture();
        let folded = fold(entries, &rows, |i| i == 0 || i == 5, &HashSet::new());
        assert_eq!(ids(&rows, &folded), ["main", "a", "b", "c", "d", "other"]);
        assert!(folded.folds.is_empty());
    }

    #[test]
    fn a_group_at_the_end_of_the_list_still_folds() {
        let (rows, mut entries) = fixture();
        entries.pop();
        let folded = fold(entries, &rows, |i| i >= 2, &HashSet::new());
        assert_eq!(ids(&rows, &folded), ["main", "a"]);
        assert_eq!(folded.folds[0].before, 2);
        assert_eq!(folded.folds[0].count, 3);
    }

    #[test]
    fn a_folder_hubs_key_starts_no_group() {
        let (rows, mut entries) = fixture();
        entries[0].2 = Some("folder:/code".into());
        let folded = fold(entries, &rows, |i| i >= 1, &HashSet::new());
        assert!(folded.folds.is_empty());
    }
}
