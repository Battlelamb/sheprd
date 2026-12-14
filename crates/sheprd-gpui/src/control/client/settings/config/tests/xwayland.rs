use super::*;

#[test]
fn changing_or_removing_the_xwayland_override_requires_a_restart() {
    for value in [Some(true), Some(false), None] {
        let output = saved("use_xwayland", value.map(toml_edit::Value::from).as_ref());
        assert!(output.text().contains("Quit and reopen Sheprd"));
        assert!(!output.text().contains("at once"));
        assert_eq!(
            output.text().contains("record keystrokes"),
            value == Some(true)
        );
        assert_eq!(output.json["message"], output.text());
    }
}

#[test]
fn live_settings_keep_their_existing_feedback() {
    assert!(
        saved("smooth_scroll", Some(&parse_value("true")))
            .text()
            .contains("at once")
    );
    assert!(
        saved("smooth_scroll", None)
            .text()
            .contains("the default applies")
    );
}
