#![allow(clippy::unwrap_used)]
use super::*;

/// Nothing is under way until an install begins.
#[test]
fn no_install_runs_at_first() {
    assert_eq!(progress(), None);
    let name = Name::try_from("default".to_owned()).unwrap();
    assert!(!making(&name));
}
