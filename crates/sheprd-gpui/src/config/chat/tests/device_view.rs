use crate::config::{Config, chat::DeviceView, preferences::Preference};

#[test]
fn device_view_defaults_to_button_and_round_trips_through_settings() -> anyhow::Result<()> {
    assert_eq!(Config::parse("")?.chat.device_view, DeviceView::Button);
    assert!(Config::parse("[chat]\ndevice_view = 'sometimes'").is_err());
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config-gpui.local.toml");
    for mode in [DeviceView::Auto, DeviceView::Off, DeviceView::Button] {
        Config::save_preference_path(Preference::ChatDeviceView(mode), &path)?;
        let saved = std::fs::read_to_string(&path)?;
        assert_eq!(Config::parse(&saved)?.chat.device_view, mode);
    }
    Ok(())
}
