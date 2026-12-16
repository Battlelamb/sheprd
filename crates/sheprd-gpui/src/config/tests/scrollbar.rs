use super::*;

#[test]
fn scrollbar_width_defaults_and_bounds() -> anyhow::Result<()> {
    for config in [
        Config::default(),
        Config::parse("")?,
        Config::parse(DEFAULT_CONFIG)?,
    ] {
        assert_eq!(config.scrollbar_width.rest(), 6.);
        assert_eq!(config.scrollbar_grab_width.pixels(), 16.);
        assert_eq!(config.scrollbar_width.hover(), 11.);
    }
    for (rest, hover) in [(2u8, 4.), (4, 8.), (9, 12.), (12, 12.)] {
        let config = Config::parse(&format!("scrollbar_width = {rest}"))?;
        assert!(config.unknown_keys.is_empty());
        assert_eq!(config.scrollbar_width.rest(), f32::from(rest));
        assert_eq!(config.scrollbar_width.hover(), hover);
    }
    for grab in [8u8, 24, 48] {
        let config = Config::parse(&format!("scrollbar_grab_width = {grab}"))?;
        assert!(config.unknown_keys.is_empty());
        assert_eq!(config.scrollbar_grab_width.pixels(), f32::from(grab));
        assert_eq!(config.scrollbar_width.rest(), 6.);
    }
    Ok(())
}

#[test]
fn scrollbar_width_cli_validates_before_writing_and_unsets() -> anyhow::Result<()> {
    let temp = TempDirectory::new()?;
    let path = temp.0.join("config-gpui.toml");
    let local = path.with_extension("local.toml");
    let daemon = temp.0.join("absent.toml");
    for (key, default, chosen, below, above) in [
        ("scrollbar_width", 6, 8, "1", "13"),
        ("scrollbar_grab_width", 16, 24, "7", "49"),
    ] {
        fs::write(&local, "")?;
        Config::edit_key_at(&local, &daemon, key, Some(parse_value(&chosen.to_string())))?;
        assert_eq!(
            Config::effective_value_at(&path, key)?,
            Some((toml::Value::Integer(chosen), Layer::Local))
        );
        let before = fs::read_to_string(&local)?;
        for value in ["-1", "0", below, above, "3.5", "true"] {
            assert!(
                Config::edit_key_at(&local, &daemon, key, Some(parse_value(value))).is_err(),
                "{value}"
            );
            assert_eq!(fs::read_to_string(&local)?, before);
        }
        Config::edit_key_at(&local, &daemon, key, None)?;
        assert_eq!(
            Config::effective_value_at(&path, key)?,
            Some((toml::Value::Integer(default), Layer::Default))
        );
    }
    Ok(())
}
