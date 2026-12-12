use super::*;

#[test]
fn config_discovery_accepts_multiple_words_and_requires_a_query() {
    assert_eq!(
        command(&["config"]),
        ControlCommand::Config(ConfigCommand::Path)
    );
    assert_eq!(
        command(&["config", "list"]),
        ControlCommand::Config(ConfigCommand::List)
    );
    let search = parse(&["config", "search", "font", "size", "--json"]).unwrap();
    assert!(search.json);
    assert_eq!(
        search.command,
        ControlCommand::Config(ConfigCommand::Search("font size".into()))
    );
    assert!(parse(&["config", "search"]).is_err());
    assert!(parse(&["config", "search", "  "]).is_err());
    assert!(parse(&["config", "list", "extra"]).is_err());
    assert!(parse(&["config", "search", "font", "--typo"]).is_err());
}
