use super::*;

#[test]
fn synthetic_move_preserves_both_versions_and_omits_ignored_files() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("laptop");
    let dst = temp.path().join("server");
    let url = "https://example.invalid/team/harbor.git";
    fs::create_dir(&src)?;
    let git = Git::at(&src);
    git.text(&["init", "-b", "main"])?;
    git.text(&["config", "user.name", "Fixture"])?;
    git.text(&["config", "user.email", "test@example.invalid"])?;
    git.text(&["config", "commit.gpgsign", "false"])?;
    git.text(&["remote", "add", "origin", url])?;
    fs::write(src.join("index.txt"), "base")?;
    fs::write(src.join("obsolete.txt"), "remove after commit")?;
    fs::write(src.join("before.txt"), "rename after commit")?;
    fs::write(src.join(".gitignore"), ".env\n")?;
    git.text(&["add", "."])?;
    git.text(&["commit", "-m", "base"])?;
    git.text(&["update-ref", "refs/remotes/origin/main", "HEAD"])?;
    fs::create_dir(&dst)?;
    Git::at(&dst).text(&["init", "-b", "main"])?;
    Git::at(&dst).text(&[
        "remote",
        "add",
        "origin",
        "git@example.invalid:team/harbor.git",
    ])?;
    let initial = git.run(&["pack-objects", "--stdout", "--all"], &[], LIMIT)?;
    Git::at(&dst).run(&["index-pack", "--stdin"], &initial, LIST)?;
    git.text(&["checkout", "-b", "topic"])?;
    fs::write(src.join("index.txt"), "commit")?;
    git.text(&["commit", "-am", "local"])?;
    fs::write(src.join("index.txt"), "staged")?;
    git.text(&["add", "index.txt"])?;
    fs::write(src.join("index.txt"), "working")?;
    git.text(&["mv", "before.txt", "after.txt"])?;
    fs::remove_file(src.join("obsolete.txt"))?;
    fs::write(src.join("new.bin"), [0, 1, 255])?;
    fs::write(src.join(".env"), "SECRET=synthetic")?;
    let before = git.text(&["status", "--porcelain"])?;
    let (snap, pack) = capture(&src)?;
    let (second, other_pack) = capture(&src)?;
    assert_eq!(snap, second);
    assert_eq!(pack, other_pack);
    assert_eq!(snap.commits.len(), 1);
    assert_eq!(snap.new_files, ["new.bin"]);
    let job = Uuid::new_v4();
    let options = places(
        &snap,
        crate::web::Folders {
            recent: vec![dst.to_string_lossy().into_owned()],
            ..Default::default()
        },
        job,
    )?;
    let work = restore(&snap, &options[0], &pack, temp.path(), job)?;
    assert_eq!(fs::read(work.join("new.bin"))?, [0, 1, 255]);
    assert!(!work.join(".env").exists());
    assert!(!work.join("obsolete.txt").exists());
    assert!(!work.join("before.txt").exists());
    assert!(work.join("after.txt").is_file());
    assert_eq!(
        Git::at(&work).text(&["show", ":obsolete.txt"])?,
        "remove after commit"
    );
    assert_eq!(Git::at(&work).text(&["show", ":index.txt"])?, "staged");
    assert_eq!(fs::read_to_string(work.join("index.txt"))?, "working");
    assert_eq!(git.text(&["status", "--porcelain"])?, before);
    let choices = places(
        &snap,
        crate::web::Folders {
            recent: vec![dst.to_string_lossy().into_owned()],
            ..Default::default()
        },
        job,
    )?;
    assert!(choices[0].branch.starts_with("topic-move-"));
    let mut clone = crate::web::Folders::default();
    clone
        .roots
        .push((temp.path().to_string_lossy().into_owned(), Vec::new()));
    let destinations = places(&snap, clone, job)?;
    assert!(destinations[0].clone);
    assert!(!destinations[0].repository.exists());
    fs::write(src.join("index.txt"), "password=synthetic")?;
    assert!(matches!(capture(&src), Err(Error::Sensitive)));
    git.text(&[
        "commit",
        "-am",
        "synthetic credential in an intermediate object",
    ])?;
    fs::write(src.join("index.txt"), "safe again")?;
    git.text(&["commit", "-am", "revert synthetic credential"])?;
    assert!(matches!(capture(&src), Err(Error::Sensitive)));
    Ok(())
}

#[test]
fn remote_and_file_boundaries() {
    assert!(canonical("https://token@host/team/name").is_err());
    assert!(canonical("file:///tmp/private").is_err());
    assert!(canonical("ssh://git@host/team/../name").is_err());
    assert!(check_path("a/.env.local").is_err());
    assert!(check_path("../file").is_err());
    assert!(check_path("private.pem").is_err());
    assert!(scan(b"-----BEGIN OPENSSH PRIVATE KEY-----").is_err());
    let mut split = vec![0xff; 64 * 1024 - 3];
    split.extend(b"password = synthetic");
    assert!(matches!(scan(&split), Err(Error::Sensitive)));
}

#[test]
fn synthetic_clone_is_published_only_when_complete_and_never_replaces_a_collision()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let repo = dir.path().join("harbor");
    let failed = publish_clone(&repo, |scratch, name| {
        fs::create_dir(scratch.join(name))?;
        Err(Error::Offline)
    });
    assert!(failed.is_err());
    assert!(!repo.exists());
    let race = publish_clone(&repo, |scratch, name| {
        fs::create_dir(scratch.join(name))?;
        fs::create_dir(&repo)?;
        fs::write(repo.join("mine"), "keep")?;
        Ok(())
    });
    assert!(race.is_err());
    assert_eq!(fs::read_to_string(repo.join("mine"))?, "keep");
    let fixture = dir.path().join("fixture");
    fs::create_dir(&fixture)?;
    Git::at(&fixture).text(&["init", "-b", "main"])?;
    fs::write(fixture.join("readme"), "fixture")?;
    let git = Git::at(&fixture);
    git.text(&["add", "readme"])?;
    git.text(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-m",
        "test",
    ])?;
    let server = dir.path().join("server");
    publish_clone(&server, |scratch, name| {
        // Only this synthetic test can clone from a local path.
        let ok = sheprd_client::new_command("git")
            .current_dir(scratch)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "clone",
                "--quiet",
                "--no-hardlinks",
                "--no-checkout",
                "--",
            ])
            .arg(&fixture)
            .arg(name)
            .status()?;
        if !ok.success() {
            return Err(Error::Repository);
        }
        checkout_clone(&scratch.join(name))
    })?;
    assert_eq!(fs::read_to_string(server.join("readme"))?, "fixture");
    assert!(
        Git::at(&server)
            .text(&["status", "--porcelain"])?
            .is_empty()
    );
    Ok(())
}
