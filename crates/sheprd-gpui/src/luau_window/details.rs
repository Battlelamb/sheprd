//! The Details provider runs on Moonframe's provider thread. Only the host
//! sets the local root. A mod can select a discovered repository or browse a
//! directory beneath that root.
use moonframe::{Data, Handle, Native};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(super) type Scope = Arc<Mutex<Option<String>>>;

/// How often an unchanged folder is read again. The provider ticks more often
/// (its `provider.toml` interval) only to notice another focused worktree,
/// which nothing else tells it about: that is read at once.
const REFRESH: Duration = Duration::from_secs(5);
/// What Git gets in all to describe the focused folder.
const GIT_BUDGET: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
pub(super) struct Details {
    pub(super) scope: Scope,
    current: Option<String>,
    repository: String,
    directory: String,
    last: Option<Value>,
    read_at: Option<Instant>,
}

impl Native for Details {
    fn start(&mut self, host: &Handle) -> Result<(), String> {
        self.tick(host);
        Ok(())
    }

    fn tick(&mut self, host: &Handle) {
        let scope = self.scope.lock().ok().and_then(|scope| scope.clone());
        if self.due(scope, Instant::now()) {
            self.read(host);
        }
    }

    fn receive(&mut self, host: &Handle, _: &str, message: Data) {
        let Some(scope) = message.get("scope").and_then(Data::as_str) else {
            return;
        };
        if self.current.as_deref() != Some(scope) {
            return;
        }
        if let Some(path) = message
            .get("reveal")
            .and_then(Data::as_str)
            .filter(|path| path.len() <= 4096)
        {
            if let Some(path) = reveal_target(Path::new(scope), path) {
                reveal(&path);
            }
            return;
        }
        if let Some(repo) = message
            .get("repository")
            .and_then(Data::as_str)
            .filter(|s| s.len() <= 4096)
        {
            repo.clone_into(&mut self.repository);
        } else if let Some(dir) = message.get("directory").and_then(Data::as_str).filter(|s| {
            s.len() <= 4096
                && Path::new(s)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
        }) {
            dir.clone_into(&mut self.directory);
        } else {
            return;
        }
        self.read(host);
    }
}

impl Details {
    /// Whether to read the folder now: at once for another folder (whose
    /// browsing starts over), and otherwise every [`REFRESH`].
    fn due(&mut self, scope: Option<String>, now: Instant) -> bool {
        if scope != self.current {
            self.current = scope;
            self.repository.clear();
            self.directory.clear();
            return true;
        }
        self.read_at
            .is_none_or(|at| now.saturating_duration_since(at) >= REFRESH)
    }

    /// Reads the current folder, and publishes it if anything changed.
    fn read(&mut self, host: &Handle) {
        let mut value = self.current.as_deref().map_or(Value::Null, |root| {
            snapshot(root, &self.repository, &self.directory, GIT_BUDGET)
        });
        self.read_at = Some(Instant::now());
        super::budget::fit(&mut value);
        if self.last.as_ref() != Some(&value) {
            host.publish_json(&value);
            self.last = Some(value);
        }
    }
}

fn reveal_target(root: &Path, supplied: &str) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let supplied = Path::new(supplied);
    let path = if supplied.is_absolute() {
        supplied.to_owned()
    } else {
        root.join(supplied)
    }
    .canonicalize()
    .ok()?;
    path.starts_with(&root).then_some(path)
}

fn reveal(path: &Path) {
    #[cfg(target_os = "linux")]
    {
        crate::file_manager::reveal_in_background(path.to_path_buf());
    }
    #[cfg(not(target_os = "linux"))]
    {
        #[cfg(target_os = "macos")]
        let result = sheprd_client::new_command("open")
            .arg("-R")
            .arg(path)
            .spawn();
        #[cfg(target_os = "windows")]
        let result = sheprd_client::new_command("explorer.exe")
            .arg(format!("/select,{}", path.display()))
            .spawn();
        if let Err(error) = result {
            tracing::warn!(category = "details", %error, "could not reveal the Details path");
        }
    }
}

fn git(root: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    let bytes = sheprd_vcs::git::git_bytes(
        root.to_str()?,
        args,
        "read project details",
        deadline,
        &|| false,
        512 * 1024,
    )
    .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn repositories(root: &Path, deadline: Instant) -> Vec<PathBuf> {
    if let Some(top) = git(root, &["rev-parse", "--show-toplevel"], deadline) {
        return vec![PathBuf::from(top.trim_end_matches(['\r', '\n']))];
    }
    let mut found = Vec::new();
    let mut queue = VecDeque::from([(root.to_owned(), 0)]);
    let mut budget = 3000usize;
    while let Some((path, depth)) = queue.pop_front() {
        if Instant::now() >= deadline || found.len() == 24 {
            break;
        }
        if path.join(".git").exists() {
            found.push(path);
        } else if depth < 5
            && let Ok(entries) = fs::read_dir(path)
        {
            for entry in entries.take(budget).flatten() {
                budget -= 1;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !name.starts_with('.')
                    && !matches!(
                        name.as_ref(),
                        "target" | "node_modules" | "build" | "dist" | "DerivedData"
                    )
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    queue.push_back((entry.path(), depth + 1));
                }
            }
        }
    }
    found.sort();
    found
}

fn checkout_counts(repo: &Path, deadline: Instant) -> HashMap<String, (String, String)> {
    let read = |args: &[&str]| git(repo, args, deadline);
    let diff = read(&[
        "diff",
        "--no-ext-diff",
        "--no-renames",
        "--numstat",
        "-z",
        "HEAD",
        "--",
    ])
    .or_else(|| {
        read(&[
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--numstat",
            "-z",
            "--cached",
            "--",
        ])
    })
    .unwrap_or_default();
    parse_counts(&diff)
}

fn parse_counts(diff: &str) -> HashMap<String, (String, String)> {
    diff.split_terminator('\0')
        .filter_map(|row| {
            let mut fields = row.splitn(3, '\t');
            // Some Git versions write CRLF warnings before the first record.
            let added = fields.next()?.rsplit('\n').next()?.trim();
            let removed = fields.next()?.trim();
            let valid = |count: &str| {
                count == "-" || count.bytes().all(|c| c.is_ascii_digit()) && !count.is_empty()
            };
            if !valid(added) || !valid(removed) {
                return None;
            }
            Some((
                fields.next()?.to_owned(),
                (added.to_owned(), removed.to_owned()),
            ))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileStatus {
    Untracked,
    Added,
    Renamed,
    Deleted,
    Modified,
    Conflict,
}

impl FileStatus {
    fn code(self) -> &'static str {
        match self {
            Self::Untracked => "?",
            Self::Added => "A",
            Self::Renamed => "R",
            Self::Deleted => "D",
            Self::Modified => "M",
            Self::Conflict => "U",
        }
    }

    /// Status propagated to ancestor directories in the file listing.
    /// Deleting or renaming a child modifies its parent directory rather than
    /// deleting or renaming the directory itself.
    fn rollup(self) -> Self {
        match self {
            Self::Conflict => Self::Conflict,
            Self::Modified | Self::Deleted | Self::Renamed => Self::Modified,
            Self::Added => Self::Added,
            Self::Untracked => Self::Untracked,
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Untracked => 1,
            Self::Added => 2,
            Self::Renamed => 3,
            Self::Deleted => 4,
            Self::Modified => 5,
            Self::Conflict => 6,
        }
    }

    fn merge(current: Option<Self>, next: Self) -> Self {
        match current {
            Some(existing) if existing.rank() >= next.rank() => existing,
            _ => next,
        }
    }
}

#[derive(Default)]
struct RepoStatus {
    /// Exact repo-relative paths (without trailing `/`) reported by Git status.
    entries: HashMap<String, FileStatus>,
    /// Rolled-up statuses for ancestor directories of dirty/untracked paths.
    dirs: HashMap<String, FileStatus>,
    /// Untracked directory prefixes (`?? dir/`), so children inside them also
    /// show as untracked when browsed.
    untracked_dirs: HashSet<String>,
    /// Exact ignored paths (`!! path` or `!! dir/`).
    ignored: HashSet<String>,
    /// Ignored directory prefixes (`!! dir/`), so descendants also show as ignored.
    ignored_dirs: HashSet<String>,
}

impl RepoStatus {
    fn has_ancestor(set: &HashSet<String>, rel: &str) -> bool {
        let mut prefix = rel;
        while let Some((parent, _)) = prefix.rsplit_once('/') {
            if set.contains(parent) {
                return true;
            }
            prefix = parent;
        }
        false
    }

    fn is_ignored(&self, rel: &str) -> bool {
        if self.entries.contains_key(rel) {
            return false;
        }
        self.ignored.contains(rel) || Self::has_ancestor(&self.ignored_dirs, rel)
    }

    fn status_of(&self, rel: &str, is_dir: bool) -> Option<FileStatus> {
        let mut status = self.entries.get(rel).copied();
        if is_dir && let Some(&rolled) = self.dirs.get(rel) {
            status = Some(FileStatus::merge(status, rolled));
        }
        if status.is_none() && Self::has_ancestor(&self.untracked_dirs, rel) {
            status = Some(FileStatus::Untracked);
        }
        status
    }
}

struct CheckoutData {
    counts: HashMap<String, (String, String)>,
    changes: Option<Vec<Value>>,
    status: RepoStatus,
}

fn classify_porcelain(x: u8, y: u8) -> FileStatus {
    match (x, y) {
        (b'?', b'?') => FileStatus::Untracked,
        (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => FileStatus::Conflict,
        (b'D', _) | (_, b'D') => FileStatus::Deleted,
        (b'R', _) | (_, b'R') | (b'C', _) | (_, b'C') => FileStatus::Renamed,
        (b'A', _) | (_, b'A') => FileStatus::Added,
        _ => FileStatus::Modified,
    }
}

fn parse_status(raw: &str, counts: &HashMap<String, (String, String)>) -> (Vec<Value>, RepoStatus) {
    let mut changes = Vec::new();
    let mut repo_status = RepoStatus::default();
    for row in raw.split_terminator('\0') {
        let bytes = row.as_bytes();
        let (Some(&x), Some(&y), Some(&sep)) = (bytes.first(), bytes.get(1), bytes.get(2)) else {
            continue;
        };
        if sep != b' ' {
            continue;
        }
        let Some(path) = row.get(3..) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        let is_dir_marker = path.ends_with('/');
        let normalized = path.trim_end_matches('/');
        if normalized.is_empty() {
            continue;
        }
        if (x, y) == (b'!', b'!') {
            repo_status.ignored.insert(normalized.to_owned());
            if is_dir_marker {
                repo_status.ignored_dirs.insert(normalized.to_owned());
            }
            continue;
        }
        if changes.len() < 200 {
            let xy = row.get(..2).map_or("", str::trim);
            changes.push(json!({
                "path": path,
                "status": xy,
                "counts": counts.get(path),
            }));
        }
        let kind = classify_porcelain(x, y);
        repo_status
            .entries
            .entry(normalized.to_owned())
            .and_modify(|existing| *existing = FileStatus::merge(Some(*existing), kind))
            .or_insert(kind);
        if kind == FileStatus::Untracked && is_dir_marker {
            repo_status.untracked_dirs.insert(normalized.to_owned());
        }
        let rolled = kind.rollup();
        let mut prefix = normalized;
        while let Some((parent, _)) = prefix.rsplit_once('/') {
            repo_status
                .dirs
                .entry(parent.to_owned())
                .and_modify(|existing| *existing = FileStatus::merge(Some(*existing), rolled))
                .or_insert(rolled);
            prefix = parent;
        }
    }
    (changes, repo_status)
}

fn checkout_data(repo: &Path, deadline: Instant) -> CheckoutData {
    let counts = checkout_counts(repo, deadline);
    let raw_status = git(
        repo,
        &[
            "status",
            "--porcelain=v1",
            "--no-renames",
            "-z",
            "--ignored=matching",
        ],
        deadline,
    )
    .or_else(|| {
        git(
            repo,
            &["status", "--porcelain=v1", "--no-renames", "-z"],
            deadline,
        )
    });
    let (changes, status) = match raw_status {
        Some(raw) => {
            let (changes, status) = parse_status(&raw, &counts);
            (Some(changes), status)
        }
        None => (None, RepoStatus::default()),
    };
    CheckoutData {
        counts,
        changes,
        status,
    }
}

fn checkout_details(repo: &Path, data: &CheckoutData, deadline: Instant) -> Value {
    let read = |args: &[&str]| git(repo, args, deadline);
    let log = read(&["log", "-60", "--format=%H%x1f%h%x1f%P%x1f%an%x1f%s%x1e"]).map(|log| {
        log.split('\x1e')
            .map(|record| record.trim_start_matches('\n'))
            .filter(|record| !record.is_empty())
            .filter_map(|record| {
                let mut fields = record.splitn(5, '\x1f');
                let sha = fields.next()?.trim();
                let short = fields.next()?.trim();
                let parents = fields.next()?.trim();
                let author = fields.next()?.trim();
                let subject = fields.next().unwrap_or("").trim_end();
                Some(json!({
                    "sha": sha,
                    "short": short,
                    "parents": parents.split_whitespace().collect::<Vec<_>>(),
                    "author": author,
                    "subject": subject,
                }))
            })
            .collect::<Vec<_>>()
    });
    let branch = read(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .or_else(|| read(&["rev-parse", "--short", "HEAD"]));
    json!({
        "path": repo,
        "branch": branch.as_deref().map(str::trim_end),
        "changes": data.changes,
        "log": log,
    })
}

fn files(
    root: &Path,
    directory: &str,
    repository: Option<&Path>,
    data: Option<&CheckoutData>,
) -> Option<Vec<Value>> {
    let root = root.canonicalize().ok()?;
    let dir = root.join(directory).canonicalize().ok()?;
    if !dir.starts_with(&root) {
        return None;
    }
    let dir_in_repo = repository
        .and_then(|path| path.canonicalize().ok())
        .and_then(|repo| {
            let rel = dir.strip_prefix(&repo).ok()?;
            Some(rel.to_string_lossy().replace('\\', "/"))
        });
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .ok()?
        .take(256)
        .flatten()
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            let name = entry.file_name().into_string().ok()?;
            (name != ".git").then_some((!kind.is_dir(), name))
        })
        .collect();
    entries.sort();
    Some(
        entries
            .into_iter()
            .map(|(file, name)| {
                let relative = Path::new(directory).join(&name);
                let repo_rel = dir_in_repo.as_deref().map(|prefix| {
                    if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}/{name}")
                    }
                });
                let change = file
                    .then(|| data?.counts.get(repo_rel.as_deref()?))
                    .flatten();
                let ignored = repo_rel
                    .as_deref()
                    .is_some_and(|rel| data.is_some_and(|d| d.status.is_ignored(rel)));
                let git_status = (!ignored)
                    .then(|| {
                        let rel = repo_rel.as_deref()?;
                        data?.status.status_of(rel, !file).map(FileStatus::code)
                    })
                    .flatten();
                json!({
                    "name": name,
                    "dir": !file,
                    "relative": relative,
                    "added": change.map(|counts| counts.0.as_str()),
                    "removed": change.map(|counts| counts.1.as_str()),
                    "git_status": git_status,
                    "ignored": ignored.then_some(true),
                })
            })
            .collect(),
    )
}

fn snapshot(scope: &str, wanted: &str, directory: &str, budget: Duration) -> Value {
    let root = Path::new(scope);
    let deadline = Instant::now() + budget;
    let repos = repositories(root, deadline);
    let selected = repos
        .iter()
        .find(|repo| repo.as_path() == Path::new(wanted))
        .or_else(|| repos.first());
    let selected_data = selected.map(|repo| checkout_data(repo, deadline));
    let git = selected
        .zip(selected_data.as_ref())
        .map(|(repo, data)| checkout_details(repo, data, deadline));
    let browsed = root.join(directory).canonicalize().ok();
    let files_repo = browsed.as_ref().and_then(|dir| {
        repos
            .iter()
            .filter(|repo| repo.canonicalize().is_ok_and(|repo| dir.starts_with(repo)))
            .max_by_key(|repo| repo.components().count())
    });
    let owned_files_data;
    let files_data = match (files_repo, selected, selected_data.as_ref()) {
        (Some(repo), Some(sel), Some(data)) if repo == sel => Some(data),
        (Some(repo), _, _) => {
            owned_files_data = checkout_data(repo, deadline);
            Some(&owned_files_data)
        }
        (None, _, _) => None,
    };
    let files = files(
        root,
        directory,
        files_repo.map(PathBuf::as_path),
        files_data,
    );
    json!({ "scope": scope, "repos": repos, "git": git, "files": files,
        "directory": directory, "parent": Path::new(directory).parent() })
}

#[cfg(test)]
mod tests;
