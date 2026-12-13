//! A moved main checkout can leave both the daemon's key and a linked
//! checkout's absolute gitdir pointer behind. Only consider repositories
//! already open on this host. Never edit the user's Git metadata.

use super::{Answer, ClientShellSnapshot, DEADLINE, FolderCheckout, Lookup};
use sheprd_client::ConnectTarget;
use sheprd_remote::teleport::Host;
use sheprd_session::Worktree;
use std::{collections::HashMap, sync::atomic::AtomicBool, time::Instant};

pub(super) fn resolve(
    target: &ConnectTarget,
    folders: &[Answer],
    snapshot: Option<&ClientShellSnapshot>,
) -> HashMap<String, FolderCheckout> {
    let mut recovered = HashMap::new();
    let Ok(host) = Host::new(target) else {
        return recovered;
    };
    let reported: HashMap<_, _> = snapshot
        .into_iter()
        .flat_map(|s| &s.workspaces)
        .filter_map(|w| Some((w.new_workspace_cwd.as_str(), w.worktree.as_ref()?)))
        .collect();
    let mut keys: Vec<_> = reported
        .values()
        .map(|tree| tree.key.as_str())
        .chain(folders.iter().filter_map(|answer| match &answer.identity {
            Lookup::Ready(Some(tree)) => Some(tree.key.as_str()),
            _ => None,
        }))
        .filter(|key| {
            key.starts_with('/') && key.ends_with("/.git") && !key.chars().any(char::is_control)
        })
        .collect();
    keys.sort_unstable();
    keys.dedup();
    // Never accept a partial list: a second registration would be ambiguous.
    if keys.is_empty()
        || keys.len() > 256
        || keys.iter().map(|key| key.len()).sum::<usize>() > 65536
    {
        return recovered;
    }
    let deadline = Instant::now() + DEADLINE;
    for answer in folders {
        let cwd = answer.cwd.as_str();
        if !cwd.starts_with('/') || cwd.chars().any(char::is_control) {
            continue;
        }
        let previous = reported.get(cwd).copied();
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let mut args = vec!["-c", VERIFY, "sheprd-rename", cwd];
        match (&answer.identity, previous) {
            (Lookup::Unavailable, old) if old.is_none_or(|tree| tree.is_linked_worktree) => {
                args.push("broken");
                args.push(old.map_or("", |tree| &tree.key));
                args.extend(keys.iter().copied());
            }
            (Lookup::Ready(Some(tree)), Some(old))
                if old.is_linked_worktree == tree.linked
                    && tree.key != old.key
                    && old.key.starts_with('/')
                    && old.key.ends_with("/.git")
                    && !old.key.chars().any(char::is_control) =>
            {
                args.extend(["moved", &old.key, &tree.key]);
            }
            _ => continue,
        }
        let Ok(output) = host.exec("sh", &args, remaining, &AtomicBool::new(false)) else {
            continue;
        };
        let Ok(key) = std::str::from_utf8(&output) else {
            continue;
        };
        if !keys.contains(&key) {
            continue;
        }
        let Some(root) = key.strip_suffix("/.git") else {
            continue;
        };
        recovered.insert(
            cwd.to_owned(),
            FolderCheckout {
                replaces: previous.map(|tree| tree.key.clone()),
                tree: Worktree {
                    key: key.to_owned(),
                    label: root.rsplit('/').next().unwrap_or_default().to_owned(),
                    linked: previous.is_none_or(|tree| tree.is_linked_worktree),
                },
            },
        );
    }
    recovered
}

// A shell that simply changed directory must keep its daemon identity.
// For a broken pointer, require the same worktree id AND its exact reverse
// registration. Read only bounded, ordinary files, even in an untrusted repo.
const VERIFY: &str = r#"
missing() {
    dir=${1%/.git}
    [ -n "$dir" ] && [ -x "${dir%/*}" ] && [ ! -e "$dir" ] && [ ! -L "$dir" ]
}
small() {
    [ -f "$1" ] && [ ! -L "$1" ] || return 1
    [ "$(head -c 4097 "$1" | wc -c)" -le 4096 ] && head -c 4096 "$1"
}
if [ "$2" = moved ]; then
    missing "$3" && printf %s "$4"
    exit
fi
cd "$1" || exit 1
reported=$3
shift 3
root=$(pwd -P) || exit 1
while [ "$root" != / ]; do
    marker=$root/.git
    if [ -e "$marker" ] || [ -L "$marker" ]; then break; fi
    root=${root%/*}
    [ -n "$root" ] || exit 1
done
pointer=$(small "$marker") || exit 1
case "$pointer" in "gitdir: "/*/.git/worktrees/*) ;; *) exit 1 ;; esac
id=${pointer##*/}
case "$id" in ''|.|..) exit 1 ;; esac
old=${pointer#gitdir: }
old=${old%/worktrees/*}
[ "$pointer" = "gitdir: $old/worktrees/$id" ] && missing "$old" || exit 1
[ -z "$reported" ] || [ "$reported" = "$old" ] || exit 1
found=
for key do
    admin=$key/worktrees/$id
    [ -f "$key/HEAD" ] && [ -f "$admin/HEAD" ] || continue
    [ "$(small "$admin/commondir")" = ../.. ] || continue
    [ "$(small "$admin/gitdir")" = "$marker" ] || continue
    [ -z "$found" ] || exit 1
    found=$key
done
printf %s "$found"
"#;
