use super::*;
use sheprd_github::pull_request::run_bytes;
use std::{
    fs,
    io::Read,
    path::{Component, Path},
};

pub(super) struct Checkout {
    pub repo: claim::Resolved,
    pub deadline: Instant,
    pub identity: String,
    pub github: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub version: u8,
    pub snapshot: String,
    pub branch: String,
    pub worktree: String,
    pub head: String,
    pub author: String,
    pub upstream: String,
    pub tip: String,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<Entry>,
    pub blocked: bool,
    pub github: bool,
    pub remote: String,
    pub destination: String,
}
impl Status {
    pub fn validate(&self, expected: &str) -> Result<()> {
        let (issued, key) = expected.split_once('.').ok_or(Error::Stale)?;
        let issued = issued.parse::<u64>().map_err(|_| Error::Stale)?;
        if now_ms().checked_sub(issued).is_none_or(|d| d > 600_000)
            || self
                .snapshot
                .split_once('.')
                .is_none_or(|(_, hash)| hash != key)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Entry {
    path: String,
    staged: String,
    unstaged: String,
    conflict: bool,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Commit {
    id: String,
    subject: String,
    author: String,
    date: String,
}

fn parse(list: &str) -> Result<Vec<Entry>> {
    let mut files: Vec<Entry> = Vec::new();
    for line in list.split_terminator('\0') {
        if files.len() >= 256 {
            return Err(Error::Limit);
        }
        let xy = line
            .get(..2)
            .filter(|s| s.is_ascii())
            .ok_or(Error::Invalid)?;
        let path = line
            .strip_prefix(xy)
            .and_then(|s| s.strip_prefix(' '))
            .ok_or(Error::Invalid)?;
        if path.is_empty()
            || path.len() > 1024
            || path.chars().any(char::is_control)
            || Path::new(path)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            || path.ends_with('/')
        {
            return Err(Error::Invalid);
        }
        let conflict = xy.contains('U') || matches!(xy, "AA" | "DD");
        let (x, y) = if xy == "??" {
            ("", "?")
        } else {
            xy.split_at(1)
        };
        // A deletion staged before a new untracked file at the same path
        // produces two porcelain records. Keep a single stable row per side.
        if let Some(previous) = files.iter_mut().find(|f| f.path == path) {
            if y != "?" || previous.staged != "D" {
                return Err(Error::Invalid);
            }
            previous.unstaged = "?".into();
        } else {
            files.push(Entry {
                path: path.into(),
                staged: x.trim().into(),
                unstaged: y.trim().into(),
                conflict,
            });
        }
    }
    Ok(files)
}

impl Checkout {
    pub(super) fn command(&self, args: &[&str]) -> std::process::Command {
        let mut cmd = sheprd_client::new_command("git");
        cmd.args([
            "-C",
            &self.repo.toplevel,
            "--no-optional-locks",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "color.ui=false",
            "-c",
            "core.quotepath=off",
        ])
        .args(args);
        cmd
    }
    pub(super) fn run(&self, args: &[&str], limit: usize) -> Result<(bool, Vec<u8>)> {
        Ok(run_bytes(
            &mut self.command(args),
            self.deadline,
            &|| false,
            limit,
        )?)
    }
    pub(super) fn git(&self, args: &[&str]) -> Result<String> {
        let (ok, bytes) = self.run(args, 1024 * 1024)?;
        if !ok {
            return Err(Error::Declined);
        }
        String::from_utf8(bytes).map_err(|_| Error::Limit)
    }
    pub(super) fn value(&self, args: &[&str]) -> Result<String> {
        Ok(self.git(args)?.trim_end_matches(['\n', '\r']).to_owned())
    }
    fn single(&self, args: &[&str]) -> Result<String> {
        let text = self.value(args)?;
        if text.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        Ok(text)
    }
    pub(super) fn head(&self) -> Result<String> {
        self.single(&["rev-parse", "--verify", "HEAD"])
    }
    fn contents(&self, path: &str, remaining: &mut usize) -> Result<Option<Vec<u8>>> {
        let root = Path::new(&self.repo.toplevel);
        let file = root.join(path);
        let meta = match file.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !meta.is_file() || !file.canonicalize()?.starts_with(root.canonicalize()?) {
            return Err(Error::Invalid);
        }
        let mut bytes = Vec::new();
        fs::File::open(&file)?
            .take(*remaining as u64 + 1)
            .read_to_end(&mut bytes)?;
        *remaining = remaining.checked_sub(bytes.len()).ok_or(Error::Limit)?;
        Ok(Some(bytes))
    }
    pub(super) fn status(&self) -> Result<Status> {
        self.read_status(false)
    }
    fn read_status(&self, owns_index_lock: bool) -> Result<Status> {
        let head = self.head()?;
        if !oid(&head) {
            return Err(Error::Checkout);
        }
        let branch = self.single(&["symbolic-ref", "--short", "HEAD"])?;
        if branch != self.repo.branch {
            return Err(Error::Stale);
        }
        let list = self.git(&[
            "status",
            "--porcelain=v1",
            "--no-renames",
            "-z",
            "-uall",
            "--ignore-submodules=none",
        ])?;
        let files = parse(&list)?;
        let blocked = (!owns_index_lock && self.repo.git_dir.join("index.lock").exists())
            || files.iter().any(|f| f.conflict)
            || [
                "MERGE_HEAD",
                "rebase-merge",
                "rebase-apply",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
                "sequencer",
                "BISECT_START",
            ]
            .iter()
            .any(|p| self.repo.git_dir.join(p).exists());
        let mut hash = Sha256::new();
        let mut remaining = 32 * 1024 * 1024;
        for entry in &files {
            if !entry.unstaged.is_empty() && !entry.conflict {
                let bytes = self.contents(&entry.path, &mut remaining)?;
                hash.update([u8::from(bytes.is_some())]);
                hash.update(Sha256::digest(bytes.unwrap_or_default()));
            }
        }
        let staged = self.git(&[
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-z",
            "HEAD",
            "--",
        ])?;
        let tracking = self.value(&[
            "for-each-ref",
            "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)",
            &format!("refs/heads/{branch}"),
        ])?;
        let mut fields = tracking.split('\0');
        let mut remote = fields.next().unwrap_or_default().to_owned();
        let mut destination = fields
            .next()
            .unwrap_or_default()
            .trim_start_matches("refs/heads/")
            .to_owned();
        let upstream = fields.next().unwrap_or_default().to_owned();
        if upstream.is_empty() {
            remote = "origin".into();
            destination = branch.clone()
        }
        let tip = if upstream.is_empty() {
            String::new()
        } else {
            self.single(&["rev-parse", "--verify", &upstream])
                .unwrap_or_default()
        };
        let (ahead, behind) = if tip.is_empty() {
            (0, 0)
        } else {
            sheprd_vcs::git::upstream::read(&self.repo.toplevel, self.deadline, &|| false)?
                .ok_or(Error::Stale)?
        };
        let author = self
            .single(&["config", "--get", "user.name"])
            .unwrap_or_default();
        let email = self
            .single(&["config", "--get", "user.email"])
            .unwrap_or_default();
        let author = format!("{author} <{email}>");
        let remote_url = self
            .value(&["remote", "get-url", "--all", &remote])
            .unwrap_or_default();
        let push_url = self
            .value(&["remote", "get-url", "--push", "--all", &remote])
            .unwrap_or_default();
        hash.update(serde_json::to_vec(&(
            &self.identity,
            &self.repo.git_dir,
            &branch,
            &head,
            &list,
            &staged,
            &tracking,
            &tip,
            &author,
            blocked,
            &remote_url,
            &push_url,
        ))?);
        let snapshot = format!("{}.{}", now_ms(), digest(hash.finalize()));
        let worktree = Path::new(&self.repo.toplevel)
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or_default()
            .to_owned();
        Ok(Status {
            version: 1,
            snapshot,
            branch,
            worktree,
            head,
            author,
            upstream,
            tip,
            ahead,
            behind,
            files,
            blocked,
            github: self.github,
            remote,
            destination,
        })
    }
    pub(super) fn read(&self, r: &Request, status: &Status) -> Result<Reply> {
        if r.action == Action::History {
            if r.offset > 10_000 {
                return Err(Error::Limit);
            }
            let log = self.git(&[
                "log",
                "--no-show-signature",
                "-z",
                "--max-count=30",
                &format!("--skip={}", r.offset),
                "--format=%H%x00%an%x00%as%x00%s",
                &status.head,
                "--",
            ])?;
            let mut fields = log.split_terminator('\0');
            let mut history = Vec::new();
            while let Some(id) = fields.next() {
                history.push(Commit {
                    id: id.into(),
                    author: fields.next().ok_or(Error::Invalid)?.into(),
                    date: fields.next().ok_or(Error::Invalid)?.into(),
                    subject: fields.next().ok_or(Error::Invalid)?.into(),
                });
            }
            return Ok(Reply {
                history,
                ..Reply::default()
            });
        }
        if r.action == Action::Detail {
            if !oid(&r.revision)
                || !self
                    .run(
                        &["merge-base", "--is-ancestor", &r.revision, &status.head],
                        4096,
                    )?
                    .0
            {
                return Err(Error::Invalid);
            }
            let text = self.git(&[
                "show",
                "--no-show-signature",
                "--no-ext-diff",
                "--no-textconv",
                "--format=fuller",
                "--stat",
                "--patch",
                &r.revision,
                "--",
            ])?;
            if text.len() > 512 * 1024 || text.lines().count() > 5000 {
                return Err(Error::Limit);
            }
            return Ok(Reply::text(text));
        }
        let [path] = r.paths.as_slice() else {
            return Err(Error::Invalid);
        };
        let f = status
            .files
            .iter()
            .find(|f| &f.path == path)
            .ok_or(Error::Stale)?;
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-renames"];
        if r.staged {
            args.push("--cached")
        }
        let text = if !r.staged && f.unstaged == "?" {
            let bytes = self
                .contents(path, &mut (512 * 1024))?
                .ok_or(Error::Stale)?;
            if bytes.contains(&0) {
                "Binary file".into()
            } else {
                String::from_utf8_lossy(&bytes).into_owned()
            }
        } else {
            args.extend(["--", path]);
            self.git(&args)?
        };
        self.status()?.validate(&r.snapshot)?;
        if text.len() > 512 * 1024 || text.lines().count() > 5000 {
            return Err(Error::Limit);
        }
        Ok(Reply::text(text))
    }
    /// Use Git's exclusive lock as the temporary index. Hooks stage into that
    /// copy, and only a successful commit publishes it to the checkout.
    fn commit_index(&self, r: &Request) -> Result<Reply> {
        // run_bytes removes inherited Git variables. Never fall back to a
        // different index when the service itself inherited an override.
        if std::env::var_os("GIT_INDEX_FILE").is_some() {
            return Err(Error::Checkout);
        }
        let index = self.repo.git_dir.join("index");
        let mut lock = tempfile::Builder::new()
            .prefix("index.lock")
            .rand_bytes(0)
            .tempfile_in(&self.repo.git_dir)?;
        self.read_status(true)?.validate(&r.snapshot)?;
        let original = copy_index(&index, &mut lock)?;
        // Git replaces its index by rename. Close the original descriptor and
        // persist the path, not the file that was open before the hooks ran.
        let lock = lock.into_temp_path();
        let mut cmd = self.command(&["commit", "-m", &r.message]);
        cmd.env("GIT_INDEX_FILE", &lock);
        let (ok, _) = run_bytes(&mut cmd, self.deadline, &|| false, 256 * 1024)
            .map_err(|_| Error::Uncertain)?;
        if !ok {
            return Err(Error::Declined);
        }
        // A writer that ignored index.lock must not lose its staged changes.
        // HEAD has already moved, so any failure here needs manual inspection.
        if copy_index(&index, &mut std::io::sink()).map_err(|_| Error::Uncertain)? != original {
            return Err(Error::Uncertain);
        }
        lock.persist(&index).map_err(|_| Error::Uncertain)?;
        Ok(Reply::text(format!(
            "Committed {}",
            self.head().map_err(|_| Error::Uncertain)?
        )))
    }

    pub(super) fn write(&self, r: &Request, status: &Status) -> Result<Reply> {
        use Action::*;
        let args = match r.action {
            Commit => {
                if r.message.trim().is_empty()
                    || r.message.len() > 4096
                    || !status.files.iter().any(|f| !f.staged.is_empty())
                {
                    return Err(Error::Invalid);
                }
                return self.commit_index(r);
            }
            FastForward => {
                if !status.files.is_empty()
                    || status.ahead != 0
                    || status.behind == 0
                    || !oid(&status.tip)
                {
                    return Err(Error::Stale);
                }
                vec!["merge", "--ff-only", "--no-overwrite-ignore", &status.tip]
            }
            Stage | Unstage | Discard => {
                if r.paths.is_empty()
                    || r.paths.len() > 256
                    || r.action == Discard && r.paths.len() != 1
                {
                    return Err(Error::Invalid);
                }
                let mut cmd = match r.action {
                    Stage => vec!["add", "--"],
                    Unstage => vec!["restore", "--staged", "--"],
                    _ => vec!["restore", "--worktree", "--"],
                };
                for path in &r.paths {
                    let f = status
                        .files
                        .iter()
                        .find(|f| &f.path == path)
                        .ok_or(Error::Stale)?;
                    if (if r.action == Unstage {
                        &f.staged
                    } else {
                        &f.unstaged
                    })
                    .is_empty()
                    {
                        return Err(Error::Stale);
                    }
                    if r.action == Discard && f.unstaged == "?" {
                        self.status()?.validate(&r.snapshot)?;
                        fs::remove_file(Path::new(&self.repo.toplevel).join(path))?;
                        return Ok(Reply::text("Deleted untracked file"));
                    }
                    cmd.push(path)
                }
                cmd
            }
            _ => return Err(Error::Invalid),
        };
        self.status()?.validate(&r.snapshot)?;
        let (ok, _) = self.run(&args, 256 * 1024).map_err(|_| Error::Uncertain)?;
        if !ok {
            return Err(Error::Declined);
        }
        Ok(Reply::text(match r.action {
            FastForward => format!("HEAD · {}", self.head().map_err(|_| Error::Uncertain)?),
            Stage => "Staged files".into(),
            Unstage => "Unstaged files".into(),
            _ => "Discarded unstaged edits".into(),
        }))
    }
}
fn copy_index(index: &Path, output: &mut impl std::io::Write) -> Result<String> {
    const LIMIT: usize = 64 * 1024 * 1024;
    let mut file = fs::File::open(index)?;
    let mut hash = Sha256::new();
    let mut remaining = LIMIT;
    let mut buf = [0; 16 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(digest(hash.finalize()));
        }
        remaining = remaining.checked_sub(n).ok_or(Error::Limit)?;
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
}
pub(super) fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
