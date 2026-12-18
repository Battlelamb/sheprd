//! A local, guarded restore of a linked turn. Never move HEAD or reset the
//! real index. The after checkpoint is the backup only if it still matches
//! every working file. A later edit needs the ordinary checkpoint workflow.
use super::{Checkout, Error, TurnKey, direct, script};
use crate::{Result, git};
use sheprd_client::shell_quote;
use sheprd_usage::Host;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Preview {
    checkout: Checkout,
    root: String,
    before: String,
    after: String,
    objects: String,
    changes: String,
}

impl Preview {
    pub fn changes(&self) -> &str {
        &self.changes
    }

    pub fn before(&self) -> &str {
        &self.before
    }

    pub fn backup(&self) -> &str {
        &self.after
    }

    pub fn branch(&self) -> &str {
        &self.checkout.branch
    }

    /// Re-resolve both refs and recheck all file guards under the same
    /// checkout claim as commits, phone writes and ordinary restores.
    pub fn restore(self) -> Result<()> {
        super::run(&self.checkout, &self.body(true)).map(drop)
    }

    fn body(&self, apply: bool) -> String {
        let action = if apply {
            r#"[ "$before $after" = "$expected" ] || exit 72
# The current checkout is already backed up by the verified after ref.
# A two-tree merge checks for untracked obstructions, including ignored
# files. Never force a checkout or reset the branch.
t read-tree -m -u "$after" "$before"
"#
        } else {
            r#"t read-tree -n -m -u "$after" "$before"
printf '%s %s\n' "$before" "$after"
g diff --no-ext-diff --no-textconv --no-color --name-status --no-renames "$after" "$before"
"#
        };
        format!(
            r#"export GIT_NO_REPLACE_OBJECTS=1
{prelude}{claim}
[ "$(pwd -P)" = {root} ] || exit 72
[ "$(g symbolic-ref -q HEAD)" = "refs/heads/$branch" ] || exit 72
for state in MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD rebase-merge rebase-apply sequencer index.lock; do
    [ ! -e "$(g rev-parse --git-path "$state")" ] || exit 69
done
expected={expected}
before=$(g rev-parse --verify "$namespace"{before}'^{{commit}}') || exit 67
after=$(g rev-parse --verify "$namespace"{after}'^{{commit}}') || exit 67
head=$(g rev-parse --verify HEAD)
[ "$(g rev-parse "$before^")" = "$head" ] || exit 72
[ "$(g rev-parse "$after^")" = "$head" ] || exit 72
g diff-index --quiet --cached "$head" -- || exit 72
# Sparse, assumed-clean and submodule entries cannot be checked this way.
flags=$(g ls-files -v)
if printf '%s\n' "$flags" | grep -q '^[^H]'; then exit 72; fi
for rev in "$before" "$after"; do
    if g ls-tree -r "$rev" | grep -q '^160000 '; then exit 72; fi
done
tmp=$(mktemp -d "${{TMPDIR:-/tmp}}/sheprd-rewind.XXXXXX")
trap 'rm -f "$tmp/index" "$tmp/index.lock"; rmdir "$tmp"' EXIT
t() {{ GIT_INDEX_FILE="$tmp/index" git -c core.fsmonitor=false "$@"; }}
t read-tree "$after"
t update-index --refresh >/dev/null || exit 72
others=$(t ls-files --others --exclude-standard)
[ -z "$others" ] || exit 72
{action}"#,
            prelude = script::prelude(&self.checkout),
            claim = if apply {
                script::claim()
            } else {
                String::new()
            },
            root = shell_quote(&self.root),
            before = shell_quote(&self.before),
            after = shell_quote(&self.after),
            expected = shell_quote(&self.objects),
        )
    }
}

/// Require the caller's canonical checkout root. A thread from a nested
/// folder must never silently restore the rest of its parent repository.
pub fn preview(root: &str, key: TurnKey) -> Result<Preview> {
    if !cfg!(any(target_os = "linux", target_os = "macos"))
        || root.chars().any(char::is_control)
        || [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
        ]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
    {
        return Err(Error::Checkout.into());
    }
    let branch = git::git(
        root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        "find the rewind branch",
        Instant::now() + Duration::from_secs(10),
        &|| false,
    )?;
    let resolved = git::claim::resolve(root, &branch)?;
    if resolved.toplevel != root {
        return Err(Error::Checkout.into());
    }
    let checkout =
        Checkout::new(Host::Local, &resolved.common_dir, Some(&branch)).ok_or(Error::Checkout)?;
    let (after, commit) = direct::turn_checkpoint(&checkout, key, direct::here)?;
    let mut plan = Preview {
        before: after.turn.as_ref().ok_or(Error::Rewind)?.before.clone(),
        after: after.id.clone(),
        checkout: checkout.clone(),
        root: root.into(),
        objects: String::new(),
        changes: String::new(),
    };
    let output = super::run(&checkout, &plan.body(false))?;
    let (objects, changes) = output.split_once('\n').ok_or(Error::Output)?;
    if changes.is_empty() || objects.split_once(' ').map(|(_, oid)| oid) != Some(commit.as_str()) {
        return Err(Error::Rewind.into());
    }
    plan.objects = objects.into();
    plan.changes = changes.into();
    Ok(plan)
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests;
