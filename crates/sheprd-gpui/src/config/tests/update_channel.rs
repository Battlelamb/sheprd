use super::*;
use crate::config::preferences::Preference;

#[test]
fn update_channel_defaults_to_stable_and_rejects_unknown_channels() -> anyhow::Result<()> {
    assert_eq!(Config::parse("")?.updates.channel, UpdateChannel::Stable);
    assert_eq!(
        Config::parse("[updates]\nchannel = 'beta'\n")?
            .updates
            .channel,
        UpdateChannel::Beta
    );
    assert_eq!(
        Config::parse("[updates]\nchannel = 'stable'\n")?
            .updates
            .channel,
        UpdateChannel::Stable
    );
    for text in [
        "[updates]\nchannel = 'nightly'\n",
        "[updates]\nchannel = true\n",
    ] {
        assert!(Config::parse(text).is_err(), "{text}");
    }
    Ok(())
}

/// Settings toggles the channel in place, keeping comments and other keys.
#[test]
fn update_channel_saves_in_place() -> anyhow::Result<()> {
    let temp = TempDirectory::new()?;
    let path = temp.0.join("config.toml");
    let original = "theme = 'Nord' # keep\n[updates]\nchannel = 'stable' # channel\n";
    fs::write(&path, original)?;
    Config::save_preference_path(Preference::UpdateChannel(UpdateChannel::Beta), &path)?;
    assert_eq!(
        fs::read_to_string(&path)?,
        original.replace("'stable'", "\"beta\"")
    );
    assert_eq!(
        Config::parse(&fs::read_to_string(&path)?)?.updates.channel,
        UpdateChannel::Beta
    );

    fs::write(&path, "theme = 'Nord'\n")?;
    Config::save_preference_path(Preference::UpdateChannel(UpdateChannel::Stable), &path)?;
    assert_eq!(
        Config::parse(&fs::read_to_string(&path)?)?.updates.channel,
        UpdateChannel::Stable
    );
    Ok(())
}

#[test]
fn auto_update_defaults_to_off_and_saves_in_place() -> anyhow::Result<()> {
    for config in [
        Config::parse("")?,
        Config::parse(DEFAULT_CONFIG)?,
        Config::parse("[updates]\nchannel = 'beta'\n")?,
        Config::parse("[updates]\nauto_update_clis = true\n")?,
    ] {
        assert!(!config.updates.auto_update);
    }
    assert!(
        !Config::parse("[updates]\nauto_update = false\n")?
            .updates
            .auto_update
    );
    assert!(
        Config::parse("[updates]\nauto_update = true\n")?
            .updates
            .auto_update
    );
    assert!(Config::parse("[updates]\nauto_update = 'yes'\n").is_err());

    let temp = TempDirectory::new()?;
    let path = temp.0.join("config.toml");
    let original = "theme = 'Nord' # keep\n[updates]\nauto_update = true # auto\n";
    fs::write(&path, original)?;
    Config::save_preference_path(Preference::AutoUpdate(false), &path)?;
    assert_eq!(
        fs::read_to_string(&path)?,
        original.replace("true", "false")
    );
    assert!(
        !Config::parse(&fs::read_to_string(&path)?)?
            .updates
            .auto_update
    );
    Config::save_preference_path(Preference::AutoUpdate(true), &path)?;
    assert!(
        Config::parse(&fs::read_to_string(&path)?)?
            .updates
            .auto_update
    );
    Ok(())
}

#[test]
fn auto_update_clis_defaults_to_on_and_saves_in_place() -> anyhow::Result<()> {
    for config in [Config::parse("")?, Config::parse(DEFAULT_CONFIG)?] {
        assert!(config.updates.auto_update_clis);
    }
    assert!(
        !Config::parse("[updates]\nauto_update_clis = false\n")?
            .updates
            .auto_update_clis
    );
    assert!(
        Config::parse("[updates]\nauto_update_clis = true\n")?
            .updates
            .auto_update_clis
    );
    assert!(Config::parse("[updates]\nauto_update_clis = 'yes'\n").is_err());

    let temp = TempDirectory::new()?;
    let path = temp.0.join("config.toml");
    let original = "theme = 'Nord' # keep\n[updates]\nauto_update_clis = true # clis\n";
    fs::write(&path, original)?;
    Config::save_preference_path(Preference::AutoUpdateClis(false), &path)?;
    assert_eq!(
        fs::read_to_string(&path)?,
        original.replace("true", "false")
    );
    assert!(
        !Config::parse(&fs::read_to_string(&path)?)?
            .updates
            .auto_update_clis
    );
    Config::save_preference_path(Preference::AutoUpdateClis(true), &path)?;
    assert!(
        Config::parse(&fs::read_to_string(&path)?)?
            .updates
            .auto_update_clis
    );
    Ok(())
}
