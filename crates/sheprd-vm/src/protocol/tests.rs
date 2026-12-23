#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use super::*;

fn round_trip<T>(value: T)
where
    T: Serialize + for<'a> Deserialize<'a> + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_vec(&value).unwrap();
    assert_eq!(serde_json::from_slice::<T>(&json).unwrap(), value);
}

#[test]
fn messages_survive_the_trip() {
    round_trip(Request::Start {
        spec: Spec {
            name: "default".to_owned(),
            cpus: 4,
            memory_gib: 8,
            width: 2560,
            height: 1600,
            fit: true,
            disk: "/machines/default/disk.img".into(),
            mac_address: "02:00:00:00:00:01".to_owned(),
            boot: Boot::Macos {
                hardware: vec![1],
                identity: vec![2],
                auxiliary: "/machines/default/auxiliary.bin".into(),
                installer: None,
            },
            state_file: Some("/machines/default/state.vzsave".into()),
            resume: true,
        },
    });
    round_trip(Request::Input {
        name: "default".to_owned(),
        input: Input::Pointer {
            pointer: Pointer::Down(Button::Left),
            x: 0.25,
            y: 0.75,
            modifiers: 0,
            clicks: 2,
        },
    });
    round_trip(Event::Changed {
        machine: Machine {
            name: "default".to_owned(),
            guest: Guest::Linux,
            fit: false,
            revision: 7,
            state: State::Failed {
                message: "no".to_owned(),
            },
        },
    });
}

#[test]
fn an_older_service_is_known_not_to_install_macos() {
    let old = r#"{"reply":"hello","protocol":1,"machines":[]}"#;
    assert_eq!(
        serde_json::from_str::<Reply>(old).unwrap(),
        Reply::Hello {
            protocol: 1,
            machines: Vec::new(),
            installs: false,
        }
    );
    round_trip(Request::InstallProgress {
        name: "mac".to_owned(),
    });
    round_trip(Reply::Installing { percent: 42 });
    round_trip(Reply::Macos {
        release: Release {
            url: "https://updates.cdn-apple.com/macos.ipsw".to_owned(),
            build: "26C91".to_owned(),
            version: "27.3.1".to_owned(),
            hardware: vec![1, 2],
            min_cpus: 2,
            min_memory_bytes: 4 << 30,
        },
    });
}

/// An older service may hear from a newer app, and the other way round.
#[test]
fn a_field_this_version_does_not_know_is_ignored() {
    let request: Request =
        serde_json::from_str(r#"{"request":"stop","name":"default","later":1}"#).unwrap();
    assert_eq!(
        request,
        Request::Stop {
            name: "default".to_owned()
        }
    );
}

#[test]
fn a_screen_is_even_and_within_bounds() {
    assert_eq!(screen_size(1001.7, 801.), (1000, 800));
    assert_eq!(screen_size(1., f64::NAN), (MIN_SIDE, MIN_SIDE));
    assert_eq!(screen_size(1e9, 1e9), (MAX_SIDE, MAX_SIDE));
}
