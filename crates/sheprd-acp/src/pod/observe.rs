//! Observe live tool changes, never history replay or the mere movement
//! of HEAD (another chat in this checkout could have moved it).
use super::{Pod, git, now, relative};
use sheprd_chat_protocol::{Tool, ToolContent, ToolKind, ToolStatus};
use sheprd_memory::pod::Action;

pub(super) struct Commit {
    sha: String,
    files: Vec<(String, Option<String>)>,
}

impl Pod {
    pub(crate) fn observe(&mut self, tool: &Tool, command: Option<&str>) {
        if !self.enabled
            || tool.parent.is_some()
            || tool.call_id.len() > 512
            || self.seen.contains(&tool.call_id)
            || tool.status == ToolStatus::Failed
        {
            return;
        }
        let done = tool.status == ToolStatus::Completed;
        if done && self.pending.is_some() {
            self.collect();
        }
        if done
            && matches!(tool.kind, ToolKind::Execute | ToolKind::Other)
            && let Some(short) = commit_id(tool, command, &self.member.branch)
        {
            if self.pending.is_some() {
                return;
            }
            let root = self.root.clone();
            let (tx, rx) = crossbeam_channel::bounded(1);
            if std::thread::Builder::new()
                .name("pod-commit".into())
                .spawn(move || {
                    if let Some(commit) = read_commit(&root, &short) {
                        let _ = tx.send(commit);
                    }
                })
                .is_ok()
            {
                self.pending = Some(rx);
                self.remember(tool);
            }
            return;
        }

        let mut files = Vec::new();
        for part in tool.content.iter().take(32) {
            if let ToolContent::Diff { new, old, path } = part
                && let Some(file) = self.relative(path)
            {
                files.push((file, symbol(new, old.as_deref())));
            }
        }
        if matches!(
            tool.kind,
            ToolKind::Edit | ToolKind::Delete | ToolKind::Move
        ) {
            for path in tool.locations.iter().take(32) {
                if let Some(file) = self.relative(path)
                    && !files.iter().any(|(f, _)| f == &file)
                {
                    files.push((file, None));
                }
            }
        }
        if files.is_empty() {
            return;
        }
        let action = if done { Action::Edit } else { Action::Plan };
        if self
            .ledger
            .record(&self.member, &action, &files, now())
            .is_ok()
            && done
        {
            self.remember(tool);
        }
    }

    fn remember(&mut self, tool: &Tool) {
        if self.seen.len() >= 64 {
            self.seen.pop_front();
        }
        self.seen.push_back(tool.call_id.clone());
    }

    pub(crate) fn collect(&mut self) {
        let Some(rx) = self.pending.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(commit) => {
                let _ = self.ledger.record(
                    &self.member,
                    &Action::Commit(commit.sha),
                    &commit.files,
                    now(),
                );
            }
            Err(crossbeam_channel::TryRecvError::Empty) => self.pending = Some(rx),
            Err(crossbeam_channel::TryRecvError::Disconnected) => {}
        }
    }
}

pub(super) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !value.as_bytes()[0].is_ascii_digit()
}

// Only name a declaration when one changed line clearly identifies it.
// Unchanged context around a diff is not evidence of symbol ownership.
fn symbol(new: &str, old: Option<&str>) -> Option<String> {
    let old = old.unwrap_or_default();
    if new.len() > 32 * 1024 || old.len() > 32 * 1024 {
        return None;
    }
    let common = new
        .lines()
        .zip(old.lines())
        .take_while(|(a, b)| a == b)
        .count();
    let mut lines = new.lines().skip(common);
    let line = lines.next()?.trim_start_matches(['+', ' ', '\t']);
    if lines.ne(old.lines().skip(common + 1)) {
        return None;
    }
    let mut words = line.split_whitespace();
    let mut keyword = words.next()?;
    while matches!(
        keyword,
        "pub" | "pub(crate)" | "async" | "export" | "static"
    ) {
        keyword = words.next()?;
    }
    if !matches!(
        keyword,
        "fn" | "def" | "const" | "class" | "function" | "struct" | "enum" | "type"
    ) {
        return None;
    }
    let name = words.next()?.split(['(', ':', '<', '=', '{']).next()?;
    identifier(name).then(|| name.to_owned())
}

fn commit_id(tool: &Tool, command: Option<&str>, branch: &str) -> Option<String> {
    if !crate::pull_requests::commits_here(command.unwrap_or(&tool.title)) {
        return None;
    }
    for item in tool.content.iter().take(16) {
        let ToolContent::Text { text } = item else {
            continue;
        };
        for line in text.lines().take(100) {
            let Some((info, _)) = line
                .trim()
                .strip_prefix('[')
                .and_then(|s| s.split_once("] "))
            else {
                continue;
            };
            let Some((name, sha)) = info.rsplit_once(' ') else {
                continue;
            };
            if name.trim_end_matches(" (root-commit)") == branch
                && (7..=64).contains(&sha.len())
                && sha.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return Some(sha.to_owned());
            }
        }
    }
    None
}

fn read_commit(root: &std::path::Path, short: &str) -> Option<Commit> {
    let bytes = git(
        root,
        &[
            "show",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-show-signature",
            "--format=%H",
            "--name-only",
            "-z",
            "HEAD",
        ],
    )
    .ok()?;
    let mut entries = bytes.split(|&c| c == 0);
    let sha = std::str::from_utf8(entries.next()?).ok()?;
    if !matches!(sha.len(), 40 | 64)
        || !sha.starts_with(short)
        || !sha.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    let files = entries
        .enumerate()
        .take(32)
        .filter_map(|(i, raw)| {
            let name = std::str::from_utf8(raw).ok()?;
            let name = if i == 0 {
                name.strip_prefix('\n').unwrap_or(name)
            } else {
                name
            };
            relative(root, root, name).map(|path| (path, None))
        })
        .collect();
    Some(Commit {
        sha: sha.to_owned(),
        files,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn changed_declarations_only() {
        assert_eq!(
            symbol(
                "pub const TIMEOUT: u32 = 25;",
                Some("pub const TIMEOUT: u32 = 10;")
            )
            .as_deref(),
            Some("TIMEOUT")
        );
        assert_eq!(
            symbol(
                "fn first() {}\nfn second() {}",
                Some("fn first() {}\nfn old() {}")
            )
            .as_deref(),
            Some("second")
        );
        assert_eq!(symbol("fn a() {}\nfn b() {}", None), None);
        assert_eq!(symbol("fn unchanged()", Some("fn unchanged()")), None);
        assert!(crate::pull_requests::commits_here(
            "git add foo && git commit -m hello"
        ));
        assert!(!crate::pull_requests::commits_here(
            "echo git commit -m hello"
        ));
        assert!(!crate::pull_requests::commits_here(
            "cd other && git commit"
        ));
    }
    #[test]
    fn verify_commit_from_the_tool_against_the_real_head_and_changed_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Creating the fixture can take longer on busy Windows runners than
        // the idle limit for background observation. Only read_commit below
        // should exercise that bounded reader.
        let run = |args: &[&str]| {
            let output = sheprd_client::new_command("git")
                .current_dir(root)
                .env("GIT_CONFIG_GLOBAL", root.join("empty"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            output.stdout
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("limits.rs"), "const CAP: u32 = 20;").unwrap();
        run(&["add", "limits.rs"]);
        let output = run(&[
            "-c",
            "user.name=Pod Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=disabled",
            "commit",
            "-m",
            "test",
        ]);
        let tool = Tool {
            call_id: "1".into(),
            title: "git commit".into(),
            kind: ToolKind::Execute,
            locations: vec![],
            content: vec![ToolContent::Text {
                text: String::from_utf8(output).unwrap(),
            }],
            status: ToolStatus::Completed,
            parent: None,
            started_ms: None,
        };
        let short = commit_id(&tool, None, "main").unwrap();
        assert!(commit_id(&tool, None, "other").is_none());
        let found = read_commit(root, &short).unwrap();
        assert_eq!(found.files, vec![("limits.rs".into(), None)]);
        assert!(read_commit(root, "0000000").is_none());
    }
}
