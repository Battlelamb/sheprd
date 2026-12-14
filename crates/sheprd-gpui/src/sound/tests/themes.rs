use super::*;

#[test]
fn themes_apply_to_notifications_and_explicit_play_but_previews_do_not_change_them() {
    let (sender, receiver) = mpsc::sync_channel(8);
    let service = Service::start(
        || {
            let mut settings = Settings::default();
            settings.sound = toml::from_str("path = 'mine.mp3'").unwrap();
            Ok(settings)
        },
        move |sound, path, config, _, _| {
            sender
                .send((sound, config.theme, path.map(std::path::Path::to_owned)))
                .unwrap();
            Ok(())
        },
    );
    let next = || receiver.recv_timeout(Duration::from_secs(3)).unwrap();
    service.configure(SoundConfig {
        enabled: false,
        theme: SoundTheme::Orc,
        volume: 42,
    });
    assert!(service.play_agent(Sound::Done, None, "muted"));
    // The explicit preview is a barrier for the muted notification.
    assert!(service.audition(Sound::Request, SoundTheme::Duck));
    assert_eq!(next(), (Sound::Request, SoundTheme::Duck, None));
    assert!(service.play(Sound::Done));
    assert_eq!(next(), (Sound::Done, SoundTheme::Orc, None));

    service.configure(SoundConfig {
        theme: SoundTheme::Arcade,
        ..Default::default()
    });
    assert!(service.play_agent(Sound::Done, Some("droid"), "filtered"));
    assert!(service.play_agent(Sound::Request, None, "active"));
    assert_eq!(next(), (Sound::Request, SoundTheme::Arcade, None));
    assert!(service.audition(Sound::Done, SoundTheme::Classic));
    assert_eq!(
        next(),
        (Sound::Done, SoundTheme::Classic, Some("mine.mp3".into()))
    );
    service.preview();
    assert_eq!(next(), (Sound::Done, SoundTheme::Classic, None));
}
