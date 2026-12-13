#![allow(clippy::unwrap_used)]

use super::*;
use std::os::unix::fs::symlink;

#[test]
fn unknown_work_even_under_a_helper_prevents_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (pid, children) in [(1, "2 "), (2, ""), (3, "")] {
        let task = root.join(format!("{pid}/task/{pid}"));
        fs::create_dir_all(&task).unwrap();
        fs::write(task.join("children"), children).unwrap();
    }
    symlink("/bin/sheprd-acp", root.join("2/exe")).unwrap();
    fs::write(root.join("2/cmdline"), b"sheprd-acp\0thread-mcp\0").unwrap();
    assert_eq!(only_helpers(1, root), Some(true));
    fs::write(root.join("2/task/2/children"), "3 ").unwrap();
    assert_eq!(only_helpers(1, root), None);
    symlink("/bin/sh", root.join("3/exe")).unwrap();
    fs::write(root.join("3/cmdline"), b"sh\0-c\0").unwrap();
    assert_eq!(only_helpers(1, root), Some(false));
}
