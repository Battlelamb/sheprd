//! A chat fork shares Git objects but never a checkout or index. Only a fresh
//! worktree is populated. Keep the snapshot out of the new branch's history.
use super::{Error, Git, Result, check_path, check_space, checkout_size, inspect_objects, oid};
use crate::web::ApiError;
use sheprd_client::herdr::worktree;
use sheprd_usage::Host;
use sheprd_vcs::{
    checkpoint::{Checkout, TurnKey, direct},
    git::claim::{self, Resolved},
};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(in crate::native) enum Files {
    After(TurnKey),
    CurrentTracked,
}

/// A successful result must be a new independent checkout of exactly the
/// requested files. Never substitute the source or another snapshot.
pub(in crate::native) trait ForkWorkspace {
    fn materialize(
        &self,
        source: &Resolved,
        files: Files,
    ) -> std::result::Result<PathBuf, ApiError>;
}

pub(in crate::native) struct GitWorkspace {
    pub(in crate::native) root: PathBuf,
}

/// Bind the ticket to the saved thread's checkout, never a parent repository
/// or a workspace whose shell has since moved elsewhere.
pub(in crate::native) fn resolve(
    folder: &Path,
    id: sheprd_chat_protocol::thread::ThreadId,
) -> Option<Resolved> {
    use sheprd_chat_protocol::thread;
    if !cfg!(any(target_os = "macos", target_os = "linux"))
        || [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
        ]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
    {
        return None;
    }
    let record = thread::Record::read(&thread::record_path(&thread::threads_dir()?, &id)).ok()?;
    if record.thread.id != id || record.cwd != folder.canonicalize().ok()? {
        return None;
    }
    let branch = Git::at(folder)
        .text(&["symbolic-ref", "--short", "HEAD"])
        .ok()?;
    let source = claim::resolve(folder.to_str()?, &branch).ok()?;
    (Path::new(&source.toplevel) == record.cwd).then_some(source)
}

impl ForkWorkspace for GitWorkspace {
    fn materialize(
        &self,
        source: &Resolved,
        files: Files,
    ) -> std::result::Result<PathBuf, ApiError> {
        let _claim = claim::claim(source)
            .map_err(|_| ApiError::Invalid("Checkout busy. Try again later."))?;
        let commit = match files {
            Files::CurrentTracked => None,
            Files::After(key) => {
                let checkout = Checkout::new(Host::Local, &source.common_dir, Some(&source.branch))
                    .ok_or(ApiError::Folder)?;
                Some(
                    direct::turn_commit(&checkout, key, direct::here).map_err(|_| {
                        ApiError::Invalid(
                            "No unique checkpoint for this turn. No worktree was created.",
                        )
                    })?,
                )
            }
        };
        create(source, &self.root, commit.as_deref()).map_err(|err| match err {
            Error::Sensitive => ApiError::Invalid(
                "Possible secrets or ignored files in this snapshot. Choose another turn.",
            ),
            Error::Checkout | Error::Limit => {
                ApiError::Invalid("The snapshot exceeds the checkout or change limits.")
            }
            Error::Changed => ApiError::Invalid("The checkout changed. Preview again."),
            _ => ApiError::Invalid(
                "Could not verify the fork. Check the repository and any new chat-fork branch.",
            ),
        })
    }
}

fn verify(source: &Resolved) -> Result<()> {
    if claim::resolve(&source.toplevel, &source.branch)
        .as_ref()
        .ok()
        != Some(source)
    {
        return Err(Error::Changed);
    }
    Ok(())
}

fn inspect(git: &Git<'_>, base: &str, tree: &str) -> Result<u64> {
    let size = checkout_size(git, tree)?;
    let names = git.run(&["ls-files", "-z"], &[], 16 * 1024 * 1024)?;
    for path in std::str::from_utf8(&names)
        .map_err(|_| Error::Repository)?
        .split_terminator('\0')
    {
        check_path(path)?;
        if path.split('/').any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "secrets.json" | ".git-credentials" | "secrets" | ".gnupg" | ".kube"
            )
        }) {
            return Err(Error::Sensitive);
        }
    }
    if !git
        .text(&["ls-files", "-ci", "--exclude-standard", "-z"])?
        .is_empty()
    {
        return Err(Error::Sensitive);
    }
    // Use the same bounded changed-object scan as a chat move. Existing
    // committed history already belongs to this repository.
    inspect_objects(git, base, base, tree, tree)?;
    Ok(size)
}

fn create(source: &Resolved, root: &Path, checkpoint: Option<&str>) -> Result<PathBuf> {
    verify(source)?;
    let cwd = Path::new(&source.toplevel);
    let git = Git::at(cwd);
    let head = git.text(&["rev-parse", "--verify", "HEAD"])?;
    let objects = PathBuf::from(git.text(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ])?);
    let scratch = tempfile::tempdir()?;
    fs::create_dir(scratch.path().join("objects"))?;
    let temp = Git {
        cwd,
        scratch: Some((scratch.path(), &objects)),
    };
    let base = match checkpoint {
        Some(commit) => {
            if !oid(commit) {
                return Err(Error::Repository);
            }
            temp.text(&["read-tree", commit])?;
            git.text(&["rev-parse", "--verify", &format!("{commit}^")])?
        }
        None => {
            // Preserve the source index byte-for-byte. Only paths currently
            // tracked in it participate, including newly staged files.
            let index = source.git_dir.join("index");
            let flags = git.run(&["ls-files", "-v", "-z"], &[], 16 * 1024 * 1024)?;
            if flags
                .split(|b| *b == 0)
                .any(|line| !line.is_empty() && !line.starts_with(b"H "))
            {
                return Err(Error::Repository);
            }
            fs::copy(index, scratch.path().join("index"))?;
            temp.text(&["add", "-u", "--", "."])?;
            head.clone()
        }
    };
    let tree = temp.text(&["write-tree"])?;
    if !oid(&base) || !oid(&tree) {
        return Err(Error::Repository);
    }
    let bytes = inspect(&temp, &base, &tree)?;
    let branch = format!("chat-fork-{}", Uuid::new_v4().simple());
    let path = root.join(
        worktree::folder(Path::new(&source.common_dir), &branch).map_err(|_| Error::Repository)?,
    );
    let parent = path.parent().ok_or(Error::Repository)?;
    // Do not even create the worktree root inside the source.
    let ancestor = parent
        .ancestors()
        .find(|dir| dir.exists())
        .ok_or(Error::Repository)?;
    if ancestor.canonicalize()?.starts_with(cwd) || path.symlink_metadata().is_ok() {
        return Err(Error::Changed);
    }
    fs::create_dir_all(parent)?;
    if !parent.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(Error::Changed);
    }
    check_space(parent, bytes)?;
    verify(source)?;
    if checkpoint.is_none() {
        // A write claim excludes other Sheprd Git writers, not editors.
        // Refuse a torn sample if a tracked file changed while scanning.
        temp.text(&["diff-files", "--quiet", "--no-ext-diff"])?;
    }
    if git.text(&["rev-parse", "HEAD"])? != head {
        return Err(Error::Changed);
    }
    // --no-checkout prevents hooks and avoids writing even transient files
    // from the historical parent. Never adopt a pre-existing branch.
    git.text(&[
        "worktree",
        "add",
        "--no-checkout",
        "-b",
        &branch,
        "--",
        path.to_str().ok_or(Error::Repository)?,
        &base,
    ])?;
    let child = Git::at(&path);
    if child.text(&["symbolic-ref", "--short", "HEAD"])? != branch
        || child.text(&["rev-parse", "HEAD"])? != base
    {
        return Err(Error::Changed);
    }
    // The temporary index holds exactly the selected snapshot. Do not
    // overwrite any file that appeared since worktree creation.
    let output = Git {
        cwd: &path,
        scratch: temp.scratch,
    };
    output.text(&["checkout-index", "--all", "--index"])?;
    output.text(&["diff-files", "--quiet"])?;
    if output.text(&["write-tree"])? != tree {
        return Err(Error::Changed);
    }
    child.text(&["read-tree", &base])?;
    Ok(path)
}

#[cfg(test)]
mod tests;
