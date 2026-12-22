//! The project and worktree a folder belongs to, read from Git's files alone:
//! an MCP client starts this program in the checkout it works in, and must not
//! wait for a Git process.

use crate::protocol::OwnerContext;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Largest `.git`, `commondir`, or `HEAD` file read.
const MAX_GIT_FILE_BYTES: u64 = 4096;

/// The project and worktree of the checkout `dir` is in, or `None` outside
/// one. A linked worktree is named after its folder, the main checkout after
/// its branch.
pub fn context_of(dir: &Path) -> Option<OwnerContext> {
    let dir = fs::canonicalize(dir).ok()?;
    let (root, dot_git) = dir
        .ancestors()
        .map(|root| (root, root.join(".git")))
        .find(|(_, dot_git)| dot_git.exists())?;
    let folder = file_name(root)?;

    let (project, worktree) = if dot_git.is_dir() {
        (folder, branch(&dot_git))
    } else {
        let link = read(&dot_git)?;
        let git_dir = root.join(link.trim().strip_prefix("gitdir:")?.trim());
        match read(&git_dir.join("commondir")) {
            Some(common) => {
                let common = fs::canonicalize(git_dir.join(common.trim())).ok()?;
                (repository_name(&common)?, Some(folder))
            }
            // A submodule has a Git directory of its own, elsewhere.
            None => (folder, branch(&git_dir)),
        }
    };
    // A name too long to show is left out, never cut into another name.
    OwnerContext::new(project.clone(), worktree)
        .or_else(|_| OwnerContext::new(project, None))
        .ok()
}

/// The repository a common Git directory belongs to: the folder holding
/// `.git`, or a bare repository's own name.
fn repository_name(common: &Path) -> Option<String> {
    let name = file_name(common)?;
    if name == ".git" || name == ".bare" {
        return file_name(common.parent()?);
    }
    Some(name.strip_suffix(".git").unwrap_or(&name).to_owned())
}

fn branch(git_dir: &Path) -> Option<String> {
    read(&git_dir.join("HEAD"))?
        .trim_end()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_owned)
}

fn file_name(path: &Path) -> Option<String> {
    Some(path.file_name()?.to_str()?.to_owned())
}

fn read(path: &PathBuf) -> Option<String> {
    let size = fs::metadata(path).ok().filter(fs::Metadata::is_file)?.len();
    (size <= MAX_GIT_FILE_BYTES)
        .then(|| fs::read_to_string(path).ok())
        .flatten()
}

#[cfg(test)]
mod tests;
