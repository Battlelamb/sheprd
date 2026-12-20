use super::*;
use std::process::Command;

/// The app's snapshot, with time for Git on a busy machine: what it reads is
/// tested here, not how fast.
fn snapshot(scope: &str, wanted: &str, directory: &str) -> Value {
    super::snapshot(scope, wanted, directory, Duration::from_secs(60))
}

#[test]
fn numstat_ignores_git_warnings_before_the_first_record() {
    let counts = parse_counts("warning: LF will be replaced by CRLF\n2\t1\tREADME.md\0");
    assert_eq!(counts.get("README.md"), Some(&("2".into(), "1".into())));
}

#[test]
fn parent_lists_child_repositories_and_reads_only_the_selected_checkout() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    for name in ["alpha", "beta"] {
        let dir = tmp.path().join(name);
        fs::create_dir(&dir)?;
        let status = Command::new("git").arg("init").arg(&dir).output()?;
        assert!(status.status.success());
        fs::write(dir.join(name), "untracked")?;
    }
    let scope = tmp.path().to_string_lossy();
    let selected = tmp.path().join("beta");
    let state = snapshot(&scope, &selected.to_string_lossy(), "alpha");
    assert_eq!(state["git"]["changes"][0]["path"], "beta");
    assert_eq!(state["files"][0]["name"], "alpha");
    assert!(snapshot(&scope, "", "..")["files"].is_null());
    Ok(())
}

#[test]
fn files_show_numstat_for_a_repository_nested_in_the_focused_folder() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("Chrome");
    fs::create_dir(&repo)?;
    let output = Command::new("git").arg("init").arg(&repo).output()?;
    assert!(output.status.success());
    fs::write(repo.join("README.md"), "before\n")?;
    for args in [vec!["add", "README.md"], vec!["commit", "-m", "initial"]] {
        let mut command = Command::new("git");
        command.arg("-C").arg(&repo);
        if args[0] == "commit" {
            command.args([
                "-c",
                "user.name=Sheprd test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
            ]);
        }
        let output = command.args(args).output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::write(repo.join("README.md"), "after\nnew line\n")?;

    let state = snapshot(
        &tmp.path().to_string_lossy(),
        &repo.to_string_lossy(),
        "Chrome",
    );
    let file = &state["files"][0];
    assert_eq!(file["name"], "README.md");
    assert_eq!(file["added"], "2", "{state}");
    assert_eq!(file["removed"], "1", "{state}");
    assert_eq!(state["git"]["log"][0]["subject"], "initial", "{state}");
    assert_eq!(state["git"]["log"][0]["parents"], json!([]), "{state}");
    assert!(state["git"]["log"][0]["sha"].is_string(), "{state}");
    Ok(())
}

#[test]
fn files_use_the_browsed_repository_even_when_git_selects_another() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    for name in ["alpha", "beta"] {
        let repo = tmp.path().join(name);
        fs::create_dir(&repo)?;
        assert!(
            Command::new("git")
                .arg("init")
                .arg(&repo)
                .status()?
                .success()
        );
        fs::write(repo.join("readme"), "before\n")?;
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["add", "readme"])
                .status()?
                .success()
        );
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args([
                    "-c",
                    "user.name=Sheprd test",
                    "-c",
                    "user.email=test@example.com",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-m",
                    "initial"
                ])
                .status()?
                .success()
        );
        fs::write(repo.join("readme"), "after\nnew\n")?;
    }
    let state = snapshot(
        &tmp.path().to_string_lossy(),
        &tmp.path().join("alpha").to_string_lossy(),
        "beta",
    );
    assert_eq!(state["files"][0]["added"], "2", "{state}");
    assert_eq!(state["files"][0]["removed"], "1", "{state}");
    Ok(())
}

#[test]
fn files_keep_counts_beyond_the_shortened_change_list() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path();
    assert!(
        Command::new("git")
            .arg("init")
            .arg(repo)
            .status()?
            .success()
    );
    for index in 0..201 {
        fs::write(repo.join(format!("file-{index:03}")), "before\n")?;
    }
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["add", "."])
            .status()?
            .success()
    );
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.name=Sheprd test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "initial"
            ])
            .status()?
            .success()
    );
    for index in 0..201 {
        fs::write(repo.join(format!("file-{index:03}")), "after\nnew\n")?;
    }
    let state = snapshot(&repo.to_string_lossy(), "", "");
    assert_eq!(state["git"]["changes"].as_array().map(Vec::len), Some(200));
    let last = state["files"]
        .as_array()
        .and_then(|files| files.iter().find(|file| file["name"] == "file-200"))
        .ok_or_else(|| anyhow::anyhow!("last file"))?;
    assert_eq!(last["added"], "2");
    assert_eq!(last["removed"], "1");
    Ok(())
}

#[test]
fn reveal_paths_stay_inside_the_focused_folder() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("project");
    fs::create_dir(&root)?;
    fs::write(root.join("README.md"), "contents")?;
    fs::write(tmp.path().join("outside.txt"), "outside")?;
    let expected = root.canonicalize()?.join("README.md");
    assert_eq!(reveal_target(&root, "README.md"), Some(expected));
    assert_eq!(reveal_target(&root, "../outside.txt"), None);
    Ok(())
}

#[test]
fn another_focused_folder_is_read_at_once_and_an_unchanged_one_every_refresh() {
    let mut details = Details::default();
    let start = Instant::now();
    let alpha = Some("/alpha".to_owned());
    assert!(details.due(alpha.clone(), start));
    details.read_at = Some(start);
    details.repository = "/alpha/repo".into();
    details.directory = "src".into();

    let soon = start + Duration::from_millis(250);
    assert!(!details.due(alpha.clone(), soon));
    // A click on another worktree must not wait for the refresh.
    assert!(details.due(Some("/beta".to_owned()), soon));
    assert_eq!(details.current.as_deref(), Some("/beta"));
    assert!(details.repository.is_empty() && details.directory.is_empty());

    details.read_at = Some(soon);
    assert!(!details.due(Some("/beta".to_owned()), soon + REFRESH / 2));
    assert!(details.due(Some("/beta".to_owned()), soon + REFRESH));
}

#[test]
fn files_report_git_status_ignored_flags_and_rolled_up_folder_status() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path();
    assert!(
        Command::new("git")
            .arg("init")
            .arg(repo)
            .status()?
            .success()
    );
    fs::write(repo.join(".gitignore"), "target/\n*.log\n")?;
    fs::create_dir_all(repo.join("src/nested"))?;
    fs::write(repo.join("src/nested/lib.rs"), "pub fn a() {}\n")?;
    fs::write(repo.join("clean.rs"), "pub fn ok() {}\n")?;
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["add", "."])
            .status()?
            .success()
    );
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.name=Sheprd test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "initial",
            ])
            .status()?
            .success()
    );

    // Modified file inside nested directory
    fs::write(
        repo.join("src/nested/lib.rs"),
        "pub fn a() {}\npub fn b() {}\n",
    )?;
    // Staged added file
    fs::write(repo.join("added.rs"), "pub fn added() {}\n")?;
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["add", "added.rs"])
            .status()?
            .success()
    );
    // Untracked file at root and untracked folder with file inside
    fs::write(repo.join("untracked.rs"), "pub fn u() {}\n")?;
    fs::create_dir_all(repo.join("new_dir"))?;
    fs::write(repo.join("new_dir/fresh.rs"), "pub fn f() {}\n")?;
    // Gitignored directory & file
    fs::create_dir_all(repo.join("target/debug"))?;
    fs::write(repo.join("target/debug/app"), "bin")?;
    fs::write(repo.join("debug.log"), "noise\n")?;

    let state = snapshot(&repo.to_string_lossy(), "", "");
    let entry = |name: &str| {
        state["files"]
            .as_array()
            .and_then(|files| files.iter().find(|f| f["name"] == name))
            .cloned()
            .unwrap_or_else(|| panic!("missing file entry {name}: {state}"))
    };

    assert_eq!(entry("clean.rs")["git_status"], Value::Null);
    assert_eq!(entry("clean.rs")["ignored"], Value::Null);
    assert_eq!(entry("added.rs")["git_status"], "A");
    assert_eq!(entry("untracked.rs")["git_status"], "?");
    assert_eq!(entry("debug.log")["ignored"], true);
    assert_eq!(entry("debug.log")["git_status"], Value::Null);
    assert_eq!(entry("target")["ignored"], true);
    assert_eq!(entry("target")["git_status"], Value::Null);
    // Rolled-up directory status: `src` contains modified `src/nested/lib.rs`,
    // and `new_dir` is an untracked folder.
    assert_eq!(entry("src")["git_status"], "M");
    assert_eq!(entry("new_dir")["git_status"], "?");

    // `git.changes` must not include ignored entries.
    let changes = state["git"]["changes"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing git.changes"))?;
    assert!(
        changes
            .iter()
            .all(|change| change["status"] != "!!" && change["path"] != "debug.log"),
        "{changes:?}"
    );

    // Browsing inside the untracked folder marks its children untracked too.
    let inside_new = snapshot(&repo.to_string_lossy(), "", "new_dir");
    assert_eq!(inside_new["files"][0]["name"], "fresh.rs");
    assert_eq!(inside_new["files"][0]["git_status"], "?");

    // Browsing inside the ignored folder marks descendants ignored too.
    let inside_target = snapshot(&repo.to_string_lossy(), "", "target");
    assert_eq!(inside_target["files"][0]["name"], "debug");
    assert_eq!(inside_target["files"][0]["ignored"], true);

    // Browsing inside `src/nested` shows `M` + numstat on `lib.rs`.
    let inside_nested = snapshot(&repo.to_string_lossy(), "", "src/nested");
    assert_eq!(inside_nested["files"][0]["name"], "lib.rs");
    assert_eq!(inside_nested["files"][0]["git_status"], "M");
    assert_eq!(inside_nested["files"][0]["added"], "1");
    Ok(())
}

#[test]
fn parse_status_rolls_up_highest_severity_to_ancestor_directories() {
    let raw = concat!(
        "?? a/b/untracked.rs\0",
        "A  a/staged.rs\0",
        " M a/b/modified.rs\0",
        "UU c/conflict.rs\0",
        " M c/other.rs\0",
        " D d/gone.rs\0",
        "!! target/\0",
    );
    let (changes, status) = parse_status(raw, &HashMap::new());
    assert_eq!(changes.len(), 6);
    assert_eq!(status.status_of("a", true), Some(FileStatus::Modified));
    assert_eq!(status.status_of("a/b", true), Some(FileStatus::Modified));
    assert_eq!(status.status_of("c", true), Some(FileStatus::Conflict));
    assert_eq!(
        status.status_of("c/conflict.rs", false),
        Some(FileStatus::Conflict)
    );
    assert_eq!(status.status_of("d", true), Some(FileStatus::Modified));
    assert_eq!(
        status.status_of("d/gone.rs", false),
        Some(FileStatus::Deleted)
    );
    assert!(status.is_ignored("target"));
    assert!(status.is_ignored("target/debug/sheprd"));
    assert!(!status.is_ignored("a/b/modified.rs"));
}

#[test]
fn details_snapshot_with_256_enriched_files_stays_within_budget() {
    let files: Vec<Value> = (0..256)
        .map(|index| {
            json!({
                "name": format!("file-{index:03}.rs"),
                "dir": false,
                "relative": format!("src/file-{index:03}.rs"),
                "added": (index % 3 == 0).then_some("12"),
                "removed": (index % 3 == 0).then_some("4"),
                "git_status": (index % 3 == 0).then_some("M"),
                "ignored": (index % 10 == 0).then_some(true),
            })
        })
        .collect();
    let mut snapshot = json!({
        "scope": "/repo",
        "repos": ["/repo"],
        "directory": "src",
        "parent": "",
        "files": files,
    });
    super::super::budget::fit(&mut snapshot);
    assert!(super::super::budget::count_values(&snapshot) <= super::super::budget::MAX_ENTRIES);
    assert_eq!(snapshot["files"].as_array().map(Vec::len), Some(256));
    assert!(snapshot["files"][1].get("git_status").is_none());
    assert!(snapshot["files"][1].get("ignored").is_none());
}
