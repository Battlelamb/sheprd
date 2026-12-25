#[test]
fn usage_suggestions_default_on_and_can_be_changed_by_settings_and_cli() {
    use crate::config::{Config, preferences::Preference};
    assert!(Config::parse("").unwrap().chat.usage_suggestions);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config-gpui.toml");
    let local = path.with_extension("local.toml");
    let daemon = directory.path().join("daemon.toml");
    std::fs::write(&local, "[chat]\nagents = ['claude', 'codex']\n").unwrap();
    let load = || Config::parse(&std::fs::read_to_string(&local).unwrap()).unwrap();
    let key = "chat.usage_suggestions";
    let effective = || Config::effective_value_at(&path, key).unwrap().unwrap().0;
    assert_eq!(effective().as_bool(), Some(true));
    let original = load();
    Config::save_preference_path(Preference::ChatUsageSuggestions(false), &local).unwrap();
    let saved = load();
    assert_eq!(effective().as_bool(), Some(false));
    assert!(!saved.chat.usage_suggestions);
    assert_eq!(saved.chat.agents, original.chat.agents);
    assert_eq!(saved.usage.show, original.usage.show);

    Config::edit_key_at(&local, &daemon, key, Some(true.into())).unwrap();
    assert!(load().chat.usage_suggestions);
    Config::edit_key_at(&local, &daemon, key, Some(false.into())).unwrap();
    assert!(!load().chat.usage_suggestions);
    assert!(Config::edit_key_at(&local, &daemon, key, None).unwrap());
    assert_eq!(effective().as_bool(), Some(true));
    assert!(load().chat.usage_suggestions);
}
