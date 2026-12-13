use super::*;
use std::{fs, os::unix::fs::symlink};

fn req(action: &str) -> Request {
    serde_json::from_value(serde_json::json!({"action":action,"branch":"main","path":"file.txt"}))
        .unwrap()
}

#[test]
fn links_aliases_and_secrets_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = disk::root(tmp.path()).unwrap();
    fs::write(tmp.path().join("a"), "content").unwrap();
    symlink("a", tmp.path().join("link")).unwrap();
    symlink("..", tmp.path().join("up")).unwrap();
    fs::hard_link(tmp.path().join("a"), tmp.path().join("alias")).unwrap();
    for path in [
        "link",
        "up/a",
        "alias",
        "a",
        "../a",
        "/a",
        "a//b",
        "c:\\foo",
        ".ENV.dev",
        "a/.git/config",
        "k.pem",
    ] {
        assert!(
            matches!(disk::read(&dir, path, READ), Err(Error::Denied)),
            "{path}"
        );
    }
}

#[test]
fn saving_guards_bytes_identity_deletion_and_copy_collision() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = disk::root(tmp.path()).unwrap();
    let path = tmp.path().join("file.txt");
    fs::write(&path, "\u{feff}a\r\nb").unwrap();
    let doc = disk::read(&dir, "file.txt", READ).unwrap();
    assert_eq!(doc.text, "a\nb");
    let mut r = req("save");
    r.revision = doc.revision;
    r.bom = true;
    r.crlf = true;
    r.text = "a\nc".into();
    let saved = disk::write(&dir, &r, || Ok(())).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}a\r\nc");
    assert!(matches!(
        disk::write(&dir, &r, || Ok(())),
        Err(Error::Conflict)
    ));
    r.revision = saved.revision;
    assert!(matches!(
        disk::write(&dir, &r, || {
            fs::write(&path, "new")?;
            Ok(())
        }),
        Err(Error::Conflict)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    fs::remove_file(path).unwrap();
    assert!(matches!(
        disk::write(&dir, &r, || Ok(())),
        Err(Error::Deleted)
    ));
    r.action = Action::Copy;
    r.destination = "copy.txt".into();
    disk::write(&dir, &r, || Ok(())).unwrap();
    assert!(matches!(
        disk::write(&dir, &r, || Ok(())),
        Err(Error::Exists)
    ));
}

#[test]
fn binary_mixed_endings_and_truncation_never_enter_the_editor() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = disk::root(tmp.path()).unwrap();
    let path = tmp.path().join("file.txt");
    fs::write(&path, "ab\r\nc\n").unwrap();
    assert!(!disk::read(&dir, "file.txt", READ).unwrap().editable);
    assert!(matches!(disk::read(&dir, "file.txt", 2), Err(Error::Large)));
    for data in [b"\0".as_slice(), &[255]] {
        fs::write(&path, data).unwrap();
        assert!(matches!(
            disk::read(&dir, "file.txt", READ),
            Err(Error::Binary)
        ));
    }
}

#[test]
fn search_respects_ignored_hidden_and_match_limits() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = disk::root(root).unwrap();
    local::git(root, &["init", "-q"]).unwrap();
    fs::write(root.join(".gitignore"), "cache\n").unwrap();
    for name in ["cache", ".hidden", ".env", "file.txt"] {
        fs::write(root.join(name), "one\nNeedle").unwrap();
    }
    let mut r = req("content");
    r.query = "needle".into();
    let results = |r: &Request| {
        let mut out = Reply::default();
        browse(root, &dir, r, &mut out).unwrap();
        out
    };
    let out = results(&r);
    assert_eq!(out.entries.len(), 1);
    assert_eq!(out.entries[0].line, Some(2));
    r.hidden = true;
    r.ignored = true;
    assert_eq!(results(&r).entries.len(), 3);
    fs::write(root.join("file.txt"), "needle\n".repeat(100)).unwrap();
    let out = results(&r);
    assert!(out.partial);
    assert_eq!(out.entries.len(), 50);
}
