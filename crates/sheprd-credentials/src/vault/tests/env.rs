#[cfg(unix)]
use crate::vault::Error;
use crate::{vault::env_store, writer::SecretValue};
use secrecy::ExposeSecret as _;

fn value(text: &str) -> SecretValue {
    SecretValue::new(text.to_owned()).unwrap()
}

fn pairs(path: &std::path::Path) -> Vec<(String, String)> {
    env_store::read(path)
        .unwrap()
        .into_iter()
        .map(|(key, value)| (key, value.expose_secret().to_owned()))
        .collect()
}

#[test]
fn upsert_read_remove_round_trip() {
    let temp = tempfile::tempdir().unwrap();
    let path = env_store::env_path(temp.path());
    assert!(pairs(&path).is_empty());
    env_store::upsert(&path, "PLAIN", &value("abc")).unwrap();
    env_store::upsert(&path, "QUOTED", &value("a b\n\"c\"\\d $e")).unwrap();
    env_store::upsert(&path, "PLAIN", &value("xyz")).unwrap();
    assert_eq!(
        pairs(&path),
        vec![
            ("PLAIN".to_owned(), "xyz".to_owned()),
            ("QUOTED".to_owned(), "a b\n\"c\"\\d $e".to_owned()),
        ]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(env_store::remove(&path, "PLAIN").unwrap());
    assert!(!env_store::remove(&path, "PLAIN").unwrap());
    assert_eq!(pairs(&path).len(), 1);
    assert!(env_store::remove(&path, "QUOTED").unwrap());
    assert!(!path.exists());
    assert!(env_store::upsert(&path, "BAD-KEY", &value("v")).is_err());
}

#[cfg(unix)]
#[test]
fn refuses_a_file_others_can_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let temp = tempfile::tempdir().unwrap();
    let path = env_store::env_path(temp.path());
    env_store::upsert(&path, "KEY", &value("v")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        env_store::read(&path),
        Err(Error::Permissions { .. })
    ));
}

#[test]
fn skips_comments_and_invalid_lines() {
    let temp = tempfile::tempdir().unwrap();
    let path = env_store::env_path(temp.path());
    env_store::upsert(&path, "KEEP", &value("1")).unwrap();
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("# comment\n\nnot a line\n9BAD=x\nKEEP=2\n");
    std::fs::write(&path, text).unwrap();
    assert_eq!(pairs(&path), vec![("KEEP".to_owned(), "2".to_owned())]);
}
