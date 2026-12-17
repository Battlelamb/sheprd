use super::{Drive, backend_in, backend_under, settings_backend};
use crate::settings::Settings;
use sheprd_automation::report::Terminals;
use sheprd_backend::TerminalBackend;

#[test]
fn reads_the_desktop_choice_and_its_older_setting() {
    assert_eq!(
        backend_in("terminal_backend = 'tmux'"),
        Some(TerminalBackend::Tmux)
    );
    assert_eq!(
        backend_in("terminal_backend = 'herdr-core'\nherdr_2_terminals = false"),
        Some(TerminalBackend::Core)
    );
    assert_eq!(
        backend_in("herdr_2_terminals = true"),
        Some(TerminalBackend::Core)
    );
    assert_eq!(
        backend_in("herdr_2_terminals = false"),
        Some(TerminalBackend::Herdr)
    );
    assert_eq!(backend_in("layout = 'compact'"), None);
    assert_eq!(backend_in("terminal_backend = 'other'"), None);
}

#[test]
fn overrides_win_and_a_managed_file_is_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config-gpui.toml");
    std::fs::write(
        &path,
        format!(
            "{}\nterminal_backend = 'herdr-core'\n",
            sheprd_client::settings_files::MANAGED_HEADER
        ),
    )
    .unwrap();
    assert_eq!(settings_backend(&path), None);
    std::fs::write(
        dir.path().join("config-gpui.local.toml"),
        "terminal_backend = 'tmux'",
    )
    .unwrap();
    assert_eq!(settings_backend(&path), Some(TerminalBackend::Tmux));

    let personal = tempfile::tempdir().unwrap();
    let path = personal.path().join("config-gpui.toml");
    std::fs::write(&path, "herdr_2_terminals = true\n").unwrap();
    assert_eq!(settings_backend(&path), Some(TerminalBackend::Core));
}

#[test]
fn the_daemon_setting_wins_over_the_desktop_then_herdr_1_is_the_fallback() {
    let pinned = Settings {
        terminals: Some(Terminals::HerdrCore),
        ..Settings::default()
    };
    let drive = Drive::choose(&pinned, Some(TerminalBackend::Tmux), true);
    assert_eq!(drive.terminals(), Terminals::HerdrCore);

    let open = Settings::default();
    for (desktop, installed, expected) in [
        (Some(TerminalBackend::Sheprd), true, Terminals::Sheprd),
        (Some(TerminalBackend::Tmux), true, Terminals::Tmux),
        (Some(TerminalBackend::Core), true, Terminals::HerdrCore),
        (Some(TerminalBackend::Herdr), false, Terminals::Herdr),
        (None, true, Terminals::Herdr),
        (None, false, Terminals::HerdrCore),
    ] {
        let drive = Drive::choose(&open, desktop, installed);
        assert_eq!(drive.terminals(), expected, "{desktop:?} {installed}");
    }
}

#[test]
fn older_herdr_settings_count_only_when_sheprd_has_none() {
    let root = tempfile::tempdir().unwrap();
    let legacy = root.path().join("herdr");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(
        legacy.join("config-gpui.local.toml"),
        "terminal_backend = 'tmux'",
    )
    .unwrap();
    assert_eq!(backend_under(root.path()), Some(TerminalBackend::Tmux));

    // Sheprd's own overrides end the search, as they end the app's, even
    // when they name no backend.
    let current = root.path().join("sheprd");
    std::fs::create_dir_all(&current).unwrap();
    std::fs::write(current.join("config-gpui.local.toml"), "theme = 'x'").unwrap();
    assert_eq!(backend_under(root.path()), None);
}

#[test]
fn a_changed_backend_is_followed_and_an_unchanged_one_kept() {
    let mut drive = Drive::choose(&Settings::default(), Some(TerminalBackend::Tmux), true);
    let same = Drive::choose(&Settings::default(), Some(TerminalBackend::Tmux), true);
    assert!(!drive.follow(same));
    let core = Drive::choose(&Settings::default(), Some(TerminalBackend::Core), true);
    assert!(drive.follow(core));
    assert_eq!(drive.terminals(), Terminals::HerdrCore);
}
