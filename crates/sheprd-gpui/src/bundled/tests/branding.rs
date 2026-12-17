use super::*;

#[test]
fn renamed_helpers_take_precedence_and_legacy_installations_still_work() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("sheprd");
    let legacy = dir.path().join("herdr-acp");
    let current = dir.path().join("sheprd-acp");
    helper(&legacy);
    assert_eq!(
        locate_in("herdr-acp", Some(&exe), None),
        Some(legacy.clone())
    );
    helper(&current);
    assert_eq!(locate_in("herdr-acp", Some(&exe), None), Some(current));
}

#[test]
fn upstream_program_names_are_not_rebranded() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("sheprd");
    helper(&dir.path().join("sheprd-core"));
    for name in ["herdr", "herdr-core", "hc"] {
        let upstream = dir.path().join(name);
        helper(&upstream);
        assert_eq!(locate_in(name, Some(&exe), None), Some(upstream));
    }
}

#[test]
fn sheprd_acp_resolves_with_windows_exe_suffix() {
    let bundle = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let exe = bundle.path().join("sheprd.exe");
    let path = std::env::join_paths([external.path()]).unwrap();

    // Found on PATH when absent from the app directory.
    let path_bin = external.path().join("sheprd-acp.exe");
    helper(&path_bin);
    assert_eq!(
        locate_in("sheprd-acp.exe", Some(&exe), Some(&path)),
        Some(path_bin)
    );

    // Bundled sibling takes precedence over PATH.
    let bundled_bin = bundle.path().join("sheprd-acp.exe");
    helper(&bundled_bin);
    assert_eq!(
        locate_in("sheprd-acp.exe", Some(&exe), Some(&path)),
        Some(bundled_bin)
    );
}
