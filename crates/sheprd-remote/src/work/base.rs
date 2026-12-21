//! What a new worktree's branch starts from when it is named on the command
//! line: a local branch, as before, else a remote-tracking branch, a tag, or
//! a commit, as Git itself would read the name.

use super::{Result, inspect::git};
use crate::teleport::Host;
use std::sync::atomic::AtomicBool;

/// A `--base` read in a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    /// `HEAD`, a local branch's full ref (`refs/heads/NAME`), or a commit's
    /// full id, for anything else, so a remote-tracking start point does not
    /// become the new branch's upstream.
    Found(String),
    /// Nothing of that name; `local` is the local branch the name probably
    /// meant, such as `main` for an `origin/main` not yet fetched.
    Missing { local: Option<String> },
}

/// Reads `name` in the repository of `checkout` on `host`: a local branch
/// first, so a tag of the same name cannot shadow it, then a full ref, a
/// remote-tracking branch, a tag, and any commit Git can name. Blocking.
pub fn resolve_base(
    host: &Host,
    checkout: &str,
    name: &str,
    cancelled: &AtomicBool,
) -> Result<Base> {
    if name == "HEAD" {
        return Ok(Base::Found(name.to_owned()));
    }
    if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
        return Ok(Base::Missing { local: None });
    }
    let local = format!("refs/heads/{name}");
    let remote = format!("refs/remotes/{name}");
    let tag = format!("refs/tags/{name}");
    let meant = name
        .split_once('/')
        .map(|(_, rest)| format!("refs/heads/{rest}"));
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname) %(objectname) %(*objectname)",
        &local,
        &remote,
        &tag,
    ];
    if name.starts_with("refs/") {
        args.push(name);
    }
    if let Some(meant) = &meant {
        args.push(meant);
    }
    let listed = git(host, checkout, &args, cancelled)?;
    // A pattern also matches refs below it, so only exact names count.
    let commit = |wanted: &str| {
        listed.lines().find_map(|line| {
            let mut words = line.split(' ');
            let (Some(refname), Some(object)) = (words.next(), words.next()) else {
                return None;
            };
            // An annotated tag's own object is not a commit; its peeled one is.
            let peeled = words.next().filter(|peeled| !peeled.is_empty());
            (refname == wanted).then(|| peeled.unwrap_or(object).to_owned())
        })
    };
    if commit(&local).is_some() {
        return Ok(Base::Found(local));
    }
    if let Some(branch) = name.strip_prefix("refs/heads/")
        && commit(name).is_some()
    {
        return Ok(Base::Found(format!("refs/heads/{branch}")));
    }
    let named = if name.starts_with("refs/") {
        commit(name)
    } else {
        None
    };
    if let Some(found) = named.or_else(|| commit(&remote)).or_else(|| commit(&tag)) {
        return Ok(Base::Found(found));
    }
    // Any other name Git reads as a commit, such as a full or short id.
    let found = git(
        host,
        checkout,
        &[
            "rev-list",
            "--max-count=1",
            "--ignore-missing",
            &format!("{name}^{{commit}}"),
            "--",
        ],
        cancelled,
    )
    .ok()
    .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()));
    if let Some(found) = found {
        return Ok(Base::Found(found));
    }
    let local = meant
        .filter(|meant| commit(meant).is_some())
        .and_then(|meant| meant.strip_prefix("refs/heads/").map(str::to_owned));
    Ok(Base::Missing { local })
}

/// The commit checked out in the worktree of `checkout` on `host`: a linked
/// worktree's own `HEAD`, not its main checkout's, for a branch made from it
/// in another clone. Blocking.
pub fn head_commit(host: &Host, checkout: &str, cancelled: &AtomicBool) -> Result<Base> {
    // `--ignore-missing` answers nothing, not an error, for a repository
    // with no commit yet, so a failure to run Git keeps its own cause.
    let found = git(
        host,
        checkout,
        &[
            "rev-list",
            "--max-count=1",
            "--ignore-missing",
            "HEAD^{commit}",
            "--",
        ],
        cancelled,
    )?;
    Ok(
        if !found.is_empty() && found.chars().all(|c| c.is_ascii_hexdigit()) {
            Base::Found(found)
        } else {
            Base::Missing { local: None }
        },
    )
}
