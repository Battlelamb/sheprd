#![allow(clippy::unwrap_used)]
use super::*;
use crate::cli::{self, Parsed};

#[test]
fn parses_status_plan_and_staged_checks() {
    let parse = |s: &str| cli::parse(s.split_whitespace().map(Into::into));
    assert_eq!(
        parse("pod --json").unwrap(),
        Parsed::Pod {
            request: Request::Status,
            json: true
        }
    );
    assert_eq!(
        parse("pod plan src/net.rs retry").unwrap(),
        Parsed::Pod {
            request: Request::Plan {
                path: "src/net.rs".into(),
                symbol: Some("retry".into())
            },
            json: false
        }
    );
    assert_eq!(
        parse("pod staged").unwrap(),
        Parsed::Pod {
            request: Request::Staged,
            json: false
        }
    );
    assert!(parse("pod plan").is_err());
    assert!(parse("pod unknown").is_err());
    assert!(matches!(parse("pod --help"), Ok(Parsed::Help)));
}

#[test]
fn observations_are_checkout_relative_and_confined() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sub = root.join("src");
    assert_eq!(
        relative(root, &sub, "net.rs").as_deref(),
        Path::new("src").join("net.rs").to_str()
    );
    assert!(relative(root, &sub, "../../other").is_none());
    assert!(relative(root, root, ".git/index").is_none());
    assert!(relative(root, &sub, "bad\npath").is_none());
}
