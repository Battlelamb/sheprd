//! Capture an index and working tree without changing the source repository.
//! The pack is built from an explicit, inspected object list including all
//! intermediate commits, never from a recursive copy of a checkout.
pub(in crate::native) mod workspace;

use super::error::{Error, Result};
use serde::{Deserialize, Serialize};
use sheprd_client::{ScriptLimits, run_script_command};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};
use uuid::Uuid;

pub(super) const LIMIT: usize = 50_000_000;
const EXPANDED: usize = 100_000_000;
const LIST: usize = 256 * 1024;
const CHECKOUT_LIMIT: u64 = 2_000_000_000;
const CHECKOUT_FILES: usize = 100_000;

#[derive(Serialize, Deserialize, Clone, Debug, Eq, PartialEq)]
pub(super) struct Snapshot {
    pub origin: String,
    pub branch: String,
    pub base: String,
    pub head: String,
    index: String,
    working: String,
    pub commits: Vec<String>,
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub new_files: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Eq, PartialEq)]
pub(super) struct Place {
    pub repository: PathBuf,
    pub branch: String,
    pub clone: bool,
}

impl Snapshot {
    pub(super) fn metadata(&self) -> Self {
        let mut data = self.clone();
        data.commits.clear();
        data.new_files.clear();
        data.staged.clear();
        data.unstaged.clear();
        data
    }
}

struct Git<'a> {
    cwd: &'a Path,
    scratch: Option<(&'a Path, &'a Path)>,
}

impl<'a> Git<'a> {
    fn at(cwd: &'a Path) -> Self {
        Self { cwd, scratch: None }
    }
    fn run(&self, args: &[&str], input: &[u8], limit: usize) -> Result<Vec<u8>> {
        let mut cmd = sheprd_client::new_command("git");
        sheprd_client::login_env::apply(&mut cmd);
        cmd.current_dir(self.cwd)
            .args([
                "--no-replace-objects",
                "--literal-pathspecs",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "protocol.file.allow=never",
                "-c",
                "gc.auto=0",
            ])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "https:ssh")
            .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
            .env("GIT_LFS_SKIP_SMUDGE", "1");
        if let Some((temp, objects)) = self.scratch {
            cmd.env("GIT_INDEX_FILE", temp.join("index"))
                .env("GIT_OBJECT_DIRECTORY", temp.join("objects"))
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects);
        }
        let mut out = Vec::new();
        run_script_command(
            cmd,
            input,
            &mut out,
            ScriptLimits {
                output: limit as u64,
                idle: Duration::from_secs(45),
            },
            &AtomicBool::new(false),
        )
        .map_err(|e| match e {
            sheprd_client::Error::ScriptOutputLimit => Error::Limit,
            e => Error::Git(e),
        })?;
        Ok(out)
    }
    fn text(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8(self.run(args, &[], LIST)?)
            .map_err(|_| Error::Repository)?
            .trim_end_matches('\n')
            .to_owned())
    }
    fn files(&self, args: &[&str]) -> Result<Vec<String>> {
        let paths = self.text(args)?;
        let mut files = Vec::new();
        for name in paths.split_terminator('\0') {
            check_path(name)?;
            files.push(name.to_owned());
        }
        Ok(files)
    }
    fn origin(&self) -> Result<String> {
        let address = self.text(&["config", "--get", "remote.origin.url"])?;
        canonical(&address)?;
        Ok(address)
    }
}

fn canonical(address: &str) -> Result<String> {
    let raw = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("ssh://git@"));
    let (host, path) = if let Some(url) = raw {
        url.split_once('/')
    } else {
        address.strip_prefix("git@").and_then(|s| s.split_once(':'))
    }
    .ok_or(Error::Repository)?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    if host.is_empty()
        || host.starts_with(['-', '.'])
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
        || !path.contains('/')
        || path.split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || !p
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        })
    {
        return Err(Error::Repository);
    }
    Ok(format!("{}/{path}", host.to_ascii_lowercase()))
}

pub(super) fn scan(bytes: &[u8]) -> Result<()> {
    // Bound the allocation for a large binary blob. Adjacent chunks
    // overlap so a credential prefix cannot straddle their boundary.
    const CHUNK: usize = 64 * 1024;
    for start in (0..bytes.len()).step_by(CHUNK) {
        let data = &bytes[start..bytes.len().min(start + CHUNK + 128)];
        let mut lower = String::from_utf8_lossy(data).into_owned();
        lower.make_ascii_lowercase();
        if [
            "private key-----",
            "ghp_",
            "gho_",
            "github_pat_",
            "sk-proj-",
            "sk-ant-",
            "xoxb-",
            "xoxp-",
            "authorization: bearer ",
            "aws_secret_access_key",
            "api_key=",
            "api_key =",
            "password=",
            "password =",
            "secret=",
            "secret =",
            "token=",
            "token =",
        ]
        .iter()
        .any(|t| lower.contains(t))
            || lower.match_indices("akia").any(|(at, _)| {
                lower
                    .as_bytes()
                    .get(at..at + 20)
                    .is_some_and(|key| key.iter().all(u8::is_ascii_alphanumeric))
            })
        {
            return Err(Error::Sensitive);
        }
    }
    Ok(())
}

fn check_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.chars().any(char::is_control)
        || path.contains('\\')
        || path
            .split('/')
            .any(|n| matches!(n, "" | "." | ".." | ".git" | ".gitmodules"))
    {
        return Err(Error::Repository);
    }
    let lower = path.to_ascii_lowercase();
    if lower.split('/').any(|n| {
        n == ".env"
            || n.starts_with(".env.")
            || matches!(
                n,
                ".envrc"
                    | ".npmrc"
                    | ".ssh"
                    | ".aws"
                    | ".pypirc"
                    | ".netrc"
                    | "id_rsa"
                    | "id_ed25519"
                    | "credentials"
                    | "credentials.json"
            )
            || [".pem", ".key", ".p12", ".pfx", ".p8"]
                .iter()
                .any(|x| n.ends_with(x))
    }) {
        return Err(Error::Sensitive);
    }
    Ok(())
}

fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn capture(cwd: &Path) -> Result<(Snapshot, Vec<u8>)> {
    let base_git = Git::at(cwd);
    if !base_git.text(&["rev-parse", "--show-prefix"])?.is_empty()
        || cwd.join(".gitmodules").exists()
    {
        return Err(Error::Repository);
    }
    let origin = base_git.origin()?;
    let branch = base_git.text(&["symbolic-ref", "--short", "HEAD"])?;
    let head = base_git.text(&["rev-parse", "HEAD"])?;
    let base = [
        format!("refs/remotes/origin/{branch}"),
        "refs/remotes/origin/HEAD".into(),
        "refs/remotes/origin/main".into(),
        "refs/remotes/origin/master".into(),
    ]
    .iter()
    .find_map(|r| base_git.text(&["merge-base", "HEAD", r]).ok())
    .ok_or(Error::Repository)?;
    let commits = base_git
        .text(&["log", "--format=%h %s", &format!("{base}..{head}")])?
        .lines()
        .map(str::to_owned)
        .collect();
    let staged = base_git.files(&[
        "diff",
        "--cached",
        "--name-only",
        "--no-renames",
        "-z",
        "HEAD",
    ])?;
    let unstaged = base_git.files(&["diff", "--name-only", "--no-renames", "-z"])?;
    let new_files = base_git.files(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    if staged.len() + unstaged.len() + new_files.len() > 4096 {
        return Err(Error::Limit);
    }
    let mut size = 0u64;
    for file in unstaged.iter().chain(&new_files) {
        if let Ok(meta) = cwd.join(file).symlink_metadata() {
            if !meta.is_file() {
                return Err(Error::Repository);
            }
            size = size.saturating_add(meta.len());
            if size > EXPANDED as u64 {
                return Err(Error::Limit);
            }
        }
    }
    let temp = tempfile::tempdir()?;
    let objects = PathBuf::from(base_git.text(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ])?);
    let original =
        base_git.text(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    fs::create_dir(temp.path().join("objects"))?;
    fs::copy(original, temp.path().join("index"))?;
    let git = Git {
        cwd,
        scratch: Some((temp.path(), &objects)),
    };
    let index = git.text(&["write-tree"])?;
    git.text(&["add", "-A", "--", "."])?;
    let working = git.text(&["write-tree"])?;
    checkout_size(&git, &working)?;
    let ids = inspect_objects(&git, &head, &base, &index, &working)?;
    let pack = git.run(
        &[
            "pack-objects",
            "--stdout",
            "--no-reuse-delta",
            "--no-reuse-object",
            "--threads=1",
        ],
        &ids,
        LIMIT,
    )?;
    let snapshot = Snapshot {
        origin,
        branch,
        base,
        head,
        index,
        working,
        commits,
        staged,
        unstaged,
        new_files,
    };
    scan(&serde_json::to_vec(&snapshot)?)?;
    Ok((snapshot, pack))
}

fn inspect_objects(
    git: &Git<'_>,
    head: &str,
    base: &str,
    index: &str,
    working: &str,
) -> Result<Vec<u8>> {
    let omit = format!("^{base}");
    let ids = git.run(
        &[
            "rev-list",
            "--objects",
            "--no-object-names",
            head,
            index,
            working,
            &omit,
        ],
        &[],
        LIST,
    )?;
    if ids.iter().filter(|b| **b == b'\n').count() > 4096 {
        return Err(Error::Limit);
    }
    let lengths = git.run(&["cat-file", "--batch-check=%(objectsize)"], &ids, LIST)?;
    let mut total = 0usize;
    for n in std::str::from_utf8(&lengths)
        .map_err(|_| Error::Repository)?
        .lines()
    {
        total = total.saturating_add(n.parse::<usize>().map_err(|_| Error::Repository)?);
        if total > EXPANDED {
            return Err(Error::Limit);
        }
    }
    let content = git.run(&["cat-file", "--batch"], &ids, EXPANDED + LIST)?;
    inspect(&content)?;
    Ok(ids)
}

fn inspect(mut batch: &[u8]) -> Result<()> {
    while !batch.is_empty() {
        let end = batch
            .iter()
            .position(|b| *b == b'\n')
            .ok_or(Error::Repository)?;
        let header = std::str::from_utf8(&batch[..end]).map_err(|_| Error::Repository)?;
        let size = header
            .split_whitespace()
            .last()
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or(Error::Repository)?;
        let mut data = batch
            .get(end + 1..end + 1 + size)
            .ok_or(Error::Repository)?;
        if header.contains(" tree ") {
            let width = header
                .split_whitespace()
                .next()
                .ok_or(Error::Repository)?
                .len()
                / 2;
            while !data.is_empty() {
                let pos = data.iter().position(|b| *b == 0).ok_or(Error::Repository)?;
                let (mode, name) = std::str::from_utf8(&data[..pos])
                    .map_err(|_| Error::Repository)?
                    .split_once(' ')
                    .ok_or(Error::Repository)?;
                if !matches!(mode, "100644" | "100755" | "40000") {
                    return Err(Error::Repository);
                }
                check_path(name)?;
                data = data.get(pos + 1 + width..).ok_or(Error::Repository)?;
            }
        } else {
            if data.starts_with(b"version https://git-lfs.github.com/spec/") {
                return Err(Error::Repository);
            }
            scan(data)?;
        }
        batch = batch.get(end + size + 2..).ok_or(Error::Repository)?;
    }
    Ok(())
}

pub(super) fn places(
    snapshot: &Snapshot,
    folders: crate::web::Folders,
    job: Uuid,
) -> Result<Vec<Place>> {
    if !oid(&snapshot.base) || !oid(&snapshot.head) || snapshot.branch.starts_with('-') {
        return Err(Error::Repository);
    }
    let remote = canonical(&snapshot.origin)?;
    let name = remote.rsplit('/').next().ok_or(Error::Repository)?;
    super::super::project::check_name(name).map_err(|_| Error::Repository)?;
    let mut found = Vec::new();
    let mut clones = Vec::new();
    let mut candidates = folders.recent;
    for (root, children) in folders.roots {
        let path = PathBuf::from(root).join(name);
        if path.join(".git").exists() {
            candidates.push(path.to_string_lossy().into_owned())
        } else if path.symlink_metadata().is_err() {
            clones.push(Place {
                repository: path,
                branch: format!("{}-move-{}", snapshot.branch, &job.to_string()[..8]),
                clone: true,
            })
        }
        candidates.extend(children.into_iter().filter(|p| p.ends_with(name)));
    }
    candidates.sort();
    candidates.dedup();
    for p in candidates.into_iter().take(64) {
        let repository = PathBuf::from(p);
        if !repository.is_absolute() || !repository.join(".git").exists() {
            continue;
        }
        let git = Git::at(&repository);
        if git.origin().and_then(|s| canonical(&s)).ok().as_ref() != Some(&remote) {
            continue;
        }
        git.text(&["cat-file", "-e", &format!("{}^{{commit}}", snapshot.base)])
            .map_err(|_| Error::Branch)?;
        let mut branch = snapshot.branch.clone();
        if let Ok(tip) = git.text(&["rev-parse", "--verify", &format!("refs/heads/{branch}")]) {
            if tip != snapshot.head
                && tip != snapshot.base
                && git
                    .text(&["merge-base", "--is-ancestor", &tip, &snapshot.base])
                    .is_err()
            {
                return Err(Error::Branch);
            }
            branch = format!("{}-move-{}", branch, &job.to_string()[..8]);
        }
        found.push(Place {
            repository,
            branch,
            clone: false,
        });
    }
    if found.is_empty() {
        found = clones
    }
    if found.is_empty() {
        return Err(Error::Repository);
    }
    Ok(found)
}

/// A small pack can name a very large existing tree. Bound the materialized
/// checkout separately and reject gitlinks and links before writing files.
fn checkout_size(git: &Git<'_>, tree: &str) -> Result<u64> {
    let entries = git.run(&["ls-tree", "-rlz", tree], &[], 16 * 1024 * 1024)?;
    let mut total = 0u64;
    for (i, entry) in entries
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .enumerate()
    {
        let header = entry
            .split(|b| *b == b'\t')
            .next()
            .ok_or(Error::Repository)?;
        let mut fields = std::str::from_utf8(header)
            .map_err(|_| Error::Repository)?
            .split_whitespace();
        if !matches!(fields.next(), Some("100644" | "100755")) {
            return Err(Error::Repository);
        }
        let bytes = fields
            .next_back()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(Error::Repository)?;
        total = total.saturating_add(bytes);
        if i >= CHECKOUT_FILES || total > CHECKOUT_LIMIT {
            return Err(Error::Checkout);
        }
    }
    Ok(total)
}

fn check_space(path: &Path, bytes: u64) -> Result<()> {
    #[cfg(unix)]
    {
        let volume = rustix::fs::statvfs(path).map_err(std::io::Error::from)?;
        if volume.f_bavail.saturating_mul(volume.f_frsize) < bytes.saturating_add(EXPANDED as u64) {
            return Err(Error::Checkout);
        }
    }
    #[cfg(not(unix))]
    let _ = (path, bytes);
    Ok(())
}

/// Clone out of view and publish it atomically. A folder created after
/// preview belongs to someone else, even if it is empty.
fn publish_clone(repo: &Path, populate: impl FnOnce(&Path, &str) -> Result<()>) -> Result<()> {
    let parent = repo.parent().ok_or(Error::Repository)?;
    let name = repo
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(Error::Repository)?;
    if repo.symlink_metadata().is_ok() {
        return Err(Error::Changed);
    }
    let scratch = tempfile::tempdir_in(parent)?;
    populate(scratch.path(), name)?;
    sheprd_client::filesystem::rename_noreplace(&scratch.path().join(name), repo)?;
    Ok(())
}

fn checkout_clone(cloned: &Path) -> Result<()> {
    let git = Git::at(cloned);
    check_space(cloned, checkout_size(&git, "HEAD")?)?;
    git.text(&["read-tree", "--reset", "-u", "HEAD"])?;
    Ok(())
}

/// New branch only. The checked out tree and the index must both match
/// before a provider is allowed to open the folder.
pub(super) fn restore(
    snapshot: &Snapshot,
    place: &Place,
    pack: &[u8],
    root: &Path,
    job: Uuid,
) -> Result<PathBuf> {
    if ![
        &snapshot.head,
        &snapshot.base,
        &snapshot.working,
        &snapshot.index,
    ]
    .iter()
    .all(|v| oid(v))
        || place.branch.starts_with('-')
        || !pack.starts_with(b"PACK")
        || pack.len() < 12
        || u32::from_be_bytes([pack[8], pack[9], pack[10], pack[11]]) > 4096
    {
        return Err(Error::Repository);
    }
    canonical(&snapshot.origin)?;
    let repo = &place.repository;
    if place.clone {
        publish_clone(repo, |dir, name| {
            check_space(dir, LIMIT as u64)?;
            Git::at(dir).text(&[
                "clone",
                "--no-checkout",
                "--no-tags",
                "--quiet",
                "--",
                &snapshot.origin,
                name,
            ])?;
            checkout_clone(&dir.join(name))
        })?;
    }
    let git = Git::at(repo);
    if canonical(&git.origin()?)? != canonical(&snapshot.origin)? {
        return Err(Error::Changed);
    }
    check_space(repo, pack.len() as u64)?;
    git.text(&["check-ref-format", "--branch", &place.branch])?;
    git.run(
        &[
            "index-pack",
            "--stdin",
            "--strict",
            "--max-input-size=50000000",
        ],
        pack,
        LIST,
    )?;
    git.text(&[
        "merge-base",
        "--is-ancestor",
        &snapshot.base,
        &snapshot.head,
    ])
    .map_err(|_| Error::Branch)?;
    inspect_objects(
        &git,
        &snapshot.head,
        &snapshot.base,
        &snapshot.index,
        &snapshot.working,
    )?;
    let path = root.join(format!("move-{job}"));
    if path.symlink_metadata().is_ok() {
        return Err(Error::Changed);
    }
    let checkout = path.to_str().ok_or(Error::Repository)?;
    fs::create_dir_all(root)?;
    check_space(root, checkout_size(&git, &snapshot.working)?)?;
    git.text(&[
        "worktree",
        "add",
        "--no-checkout",
        "-b",
        &place.branch,
        "--",
        checkout,
        &snapshot.head,
    ])?;
    let work = Git::at(&path);
    work.text(&["read-tree", "--reset", "-u", &snapshot.working])?;
    work.text(&["diff-files", "--quiet"])?;
    work.text(&["read-tree", &snapshot.index])?;
    if work.text(&["write-tree"])? != snapshot.index
        || work.text(&["rev-parse", "HEAD"])? != snapshot.head
    {
        return Err(Error::Changed);
    }
    Ok(path)
}

#[cfg(test)]
mod tests;
