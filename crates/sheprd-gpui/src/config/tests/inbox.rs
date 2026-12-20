use super::*;
use crate::{config::preferences::Preference, inbox::InboxConfig};
use std::time::Duration;

#[test]
fn an_answer_waits_a_moment_unless_the_config_says() -> anyhow::Result<()> {
    for config in [
        Config::default(),
        Config::parse("")?,
        Config::parse(DEFAULT_CONFIG)?,
    ] {
        assert_eq!(config.inbox, InboxConfig::default());
        assert_eq!(config.inbox.undo(), Duration::from_millis(1500));
    }
    let off = Config::parse("[inbox]\nundo_ms = 0\n")?.inbox;
    assert!(off.undo().is_zero());
    // Set alone, it leaves the shortcut as it was.
    assert_eq!(off.shortcut, InboxConfig::default().shortcut);
    Ok(())
}

#[test]
fn a_moment_out_of_range_is_refused() {
    for wrong in ["10001", "-1", "\"fast\""] {
        let text = format!("[inbox]\nundo_ms = {wrong}\n");
        assert!(Config::parse(&text).is_err(), "{wrong}");
    }
}

#[test]
fn the_settings_row_saves_the_moment() -> anyhow::Result<()> {
    let temp = TempDirectory::new()?;
    let path = temp.0.join("local.toml");
    fs::write(&path, "# personal\n[inbox]\nshortcut = \"\"\n")?;
    Config::save_preference_path(Preference::InboxUndo(3000), &path)?;
    let text = fs::read_to_string(&path)?;
    assert!(text.contains("# personal"));
    let config = Config::parse(&text)?;
    assert_eq!(config.inbox.undo(), Duration::from_secs(3));
    assert_eq!(config.inbox.shortcut, "");
    Ok(())
}
