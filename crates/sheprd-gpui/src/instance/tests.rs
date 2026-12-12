use super::*;
use core::prelude::v1::test;

#[test]
fn only_the_flag_asks_for_a_new_app() {
    let args = |list: &[&str]| list.iter().map(Into::into).collect::<Vec<_>>();
    assert!(wants_new(&args(&["--new-instance"])));
    assert!(wants_new(&args(&["--classic", "--new-instance"])));
    assert!(!wants_new(&args(&[])));
    assert!(!wants_new(&args(&["--classic"])));
}
