use super::*;
use crate::config::preferences::Preference;

#[test]
fn xwayland_is_opt_in_and_read_at_startup_from_settings_and_cli() -> anyhow::Result<()> {
    assert!(!Config::default().use_xwayland);
    assert!(!Config::parse(DEFAULT_CONFIG)?.use_xwayland);
    assert!(Config::parse("use_xwayland = 'true'").is_err());

    let dir = TempDirectory::new()?;
    let managed = dir.0.join("config-gpui.toml");
    let local = dir.0.join("config-gpui.local.toml");
    let daemon = dir.0.join("config.toml");
    Config::save_preference_path(Preference::UseXwayland(true), &local)?;
    assert!(Config::load_startup_path(&managed, &daemon)?.use_xwayland);
    assert!(Config::edit_key_at(
        &local,
        &daemon,
        "use_xwayland",
        Some(parse_value("false"))
    )?);
    assert!(!Config::load_startup_path(&managed, &daemon)?.use_xwayland);
    Ok(())
}
