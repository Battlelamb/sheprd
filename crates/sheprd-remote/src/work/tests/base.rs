use super::*;

fn resolve(fixture: &Fixture, name: &str) -> Base {
    resolve_base(
        &fixture.host(),
        &fixture.repo.display().to_string(),
        name,
        &AtomicBool::new(false),
    )
    .unwrap()
}

/// A fixture with `origin/main` one commit ahead of `main`, a tag `v1`
/// (annotated) on `main`, and a tag named like the `main` branch.
fn with_refs() -> (Fixture, String, String) {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let main = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "b"]);
    let ahead = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["update-ref", "refs/remotes/origin/main", &ahead]);
    git(repo, &["update-ref", "refs/remotes/origin/staging", &ahead]);
    git(repo, &["reset", "-q", "--hard", &main]);
    git(repo, &["tag", "-a", "-m", "one", "v1"]);
    git(repo, &["tag", "main", &ahead]);
    (fixture, main, ahead)
}

#[test]
fn a_local_branch_stays_a_full_branch_ref_even_when_a_tag_shares_its_name() {
    let (fixture, ..) = with_refs();
    assert_eq!(
        resolve(&fixture, "main"),
        Base::Found("refs/heads/main".into())
    );
    assert_eq!(
        resolve(&fixture, "refs/heads/main"),
        Base::Found("refs/heads/main".into())
    );
    assert_eq!(resolve(&fixture, "HEAD"), Base::Found("HEAD".into()));
}

#[test]
fn a_remote_branch_tag_or_commit_becomes_its_commit() {
    let (fixture, main, ahead) = with_refs();
    assert_eq!(resolve(&fixture, "origin/main"), Base::Found(ahead.clone()));
    assert_eq!(
        resolve(&fixture, "refs/remotes/origin/staging"),
        Base::Found(ahead.clone())
    );
    // The annotated tag's commit, not the tag object.
    assert_eq!(resolve(&fixture, "v1"), Base::Found(main.clone()));
    assert_eq!(resolve(&fixture, &ahead[..10]), Base::Found(ahead.clone()));
    assert_eq!(resolve(&fixture, &main), Base::Found(main));
}

#[test]
fn a_missing_name_suggests_the_local_branch_it_probably_meant() {
    let (fixture, ..) = with_refs();
    assert_eq!(
        resolve(&fixture, "upstream/main"),
        Base::Missing {
            local: Some("main".into())
        }
    );
    assert_eq!(resolve(&fixture, "staging"), Base::Missing { local: None });
    assert_eq!(resolve(&fixture, "--all"), Base::Missing { local: None });
}

#[test]
fn a_commit_resolved_base_makes_a_branch_without_an_upstream() {
    let (fixture, _, ahead) = with_refs();
    let Base::Found(base) = resolve(&fixture, "origin/main") else {
        panic!("origin/main resolves");
    };
    let created = create(
        &fixture.host(),
        &Repository::Herdr2 {
            checkout: fixture.repo.display().to_string(),
        },
        &NewWorktree {
            branch: "claude/test",
            base: &base,
            label: None,
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    let path = Path::new(&created.path);
    assert_eq!(git(path, &["rev-parse", "HEAD"]), ahead);
    let upstream = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--abbrev-ref", "@{upstream}"])
        .envs(GIT_ENV)
        .output()
        .unwrap();
    assert!(!upstream.status.success(), "no upstream is set");
}

#[test]
fn a_linked_worktree_gives_its_own_head_commit() {
    let (fixture, main, _) = with_refs();
    let linked = fixture.repo.with_file_name("linked");
    git(
        &fixture.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane",
            &linked.display().to_string(),
        ],
    );
    git(&linked, &["commit", "-q", "--allow-empty", "-m", "lane"]);
    let lane = git(&linked, &["rev-parse", "HEAD"]);
    let head = |path: &Path| {
        head_commit(
            &fixture.host(),
            &path.display().to_string(),
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    assert_eq!(head(&linked), Base::Found(lane));
    assert_eq!(head(&fixture.repo), Base::Found(main));
    // A folder Git cannot read keeps its own error.
    let gone = fixture.repo.with_file_name("gone");
    assert!(
        head_commit(
            &fixture.host(),
            &gone.display().to_string(),
            &AtomicBool::new(false)
        )
        .is_err()
    );
}
