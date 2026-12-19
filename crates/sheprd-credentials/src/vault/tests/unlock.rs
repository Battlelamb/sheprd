use crate::vault::{
    Error, KeyWrappers, LockEvent, Presence, UNLOCK_WINDOW, UnlockDuration, UnlockMethod,
    UnlockSession, VaultKey,
};
use std::time::{Duration, Instant};

const PRESENT: Presence = Presence {
    user_present: true,
    hardware_backed: true,
};

fn phone(id: &str) -> UnlockMethod {
    UnlockMethod::PairedPhone {
        device_id: id.to_owned(),
    }
}

#[test]
fn several_methods_wrap_one_key_and_removal_is_independent() {
    let key = VaultKey::generate().unwrap();
    let fido = UnlockMethod::Fido2 {
        credential_id: "cred".to_owned(),
    };
    let mut wrappers = KeyWrappers::default();
    wrappers
        .wrap(&key, UnlockMethod::TouchId, b"touch secret", PRESENT)
        .unwrap();
    wrappers
        .wrap(&key, fido.clone(), b"hmac secret", PRESENT)
        .unwrap();
    for (method, secret) in [
        (&UnlockMethod::TouchId, &b"touch secret"[..]),
        (&fido, b"hmac secret"),
    ] {
        assert_eq!(
            wrappers.unwrap(method, secret, PRESENT).unwrap().expose(),
            key.expose()
        );
    }
    assert!(matches!(
        wrappers.unwrap(&fido, b"wrong", PRESENT),
        Err(Error::Open)
    ));
    assert!(wrappers.remove(&UnlockMethod::TouchId));
    assert!(matches!(
        wrappers.unwrap(&UnlockMethod::TouchId, b"touch secret", PRESENT),
        Err(Error::UnknownUnlockMethod)
    ));
    assert_eq!(
        wrappers
            .unwrap(&fido, b"hmac secret", PRESENT)
            .unwrap()
            .expose(),
        key.expose()
    );
    let json = serde_json::to_string(&wrappers).unwrap();
    assert!(json.contains("\"kind\":\"fido2\""));
}

#[test]
fn software_only_keys_and_missing_presence_are_refused() {
    let key = VaultKey::generate().unwrap();
    let mut wrappers = KeyWrappers::default();
    let software = Presence {
        user_present: true,
        hardware_backed: false,
    };
    let absent = Presence {
        user_present: false,
        hardware_backed: true,
    };
    let gpg = UnlockMethod::CardGpg {
        fingerprint: "ABCD".to_owned(),
    };
    let fido = UnlockMethod::Fido2 {
        credential_id: "c".to_owned(),
    };
    assert!(matches!(
        wrappers.wrap(&key, gpg, b"s", software),
        Err(Error::HardwarePresenceRequired)
    ));
    assert!(matches!(
        wrappers.wrap(&key, fido.clone(), b"s", absent),
        Err(Error::HardwarePresenceRequired)
    ));
    assert!(matches!(
        wrappers.wrap(&key, UnlockMethod::PlatformKeyring, b"s", absent),
        Err(Error::HardwarePresenceRequired)
    ));
    // The keyring's secret is software: a click alone never opens it.
    assert!(matches!(
        wrappers.wrap(&key, UnlockMethod::PlatformKeyring, b"s", software),
        Err(Error::HardwarePresenceRequired)
    ));
    wrappers
        .wrap(&key, UnlockMethod::PlatformKeyring, b"s", PRESENT)
        .unwrap();
    assert!(matches!(
        wrappers.unwrap(&UnlockMethod::PlatformKeyring, b"s", software),
        Err(Error::HardwarePresenceRequired)
    ));
    // Platform authenticators need presence, not a token.
    wrappers
        .wrap(&key, UnlockMethod::WindowsHello, b"sig", software)
        .unwrap();
    wrappers.wrap(&key, fido.clone(), b"s", PRESENT).unwrap();
    assert!(matches!(
        wrappers.unwrap(&fido, b"s", absent),
        Err(Error::HardwarePresenceRequired)
    ));
}

#[test]
fn just_once_locks_after_one_action() {
    let now = Instant::now();
    let mut session = UnlockSession::new(
        VaultKey::generate().unwrap(),
        UnlockDuration::JustOnce,
        UnlockMethod::TouchId,
        now,
    );
    assert!(session.is_unlocked(now));
    assert_eq!(session.with_key(now, |_| 1).unwrap(), 1);
    assert!(!session.is_unlocked(now));
    assert!(matches!(session.with_key(now, |_| ()), Err(Error::Locked)));
}

#[test]
fn ten_minute_window_counts_down_and_expires() {
    let now = Instant::now();
    let mut session = UnlockSession::new(
        VaultKey::generate().unwrap(),
        UnlockDuration::TenMinutes,
        phone("p1"),
        now,
    );
    session.with_key(now, |_| ()).unwrap();
    session
        .with_key(now + Duration::from_secs(60), |_| ())
        .unwrap();
    assert_eq!(
        session.remaining(now + Duration::from_secs(60)),
        Some(UNLOCK_WINDOW - Duration::from_secs(60))
    );
    assert!(matches!(
        session.with_key(now + UNLOCK_WINDOW, |_| ()),
        Err(Error::Locked)
    ));
    assert_eq!(session.remaining(now), None);
}

#[test]
fn lock_events_end_the_window() {
    let now = Instant::now();
    let make = || {
        UnlockSession::new(
            VaultKey::generate().unwrap(),
            UnlockDuration::TenMinutes,
            phone("p1"),
            now,
        )
    };
    for event in [
        LockEvent::ScreenLocked,
        LockEvent::Sleep,
        LockEvent::UserSwitched,
        LockEvent::Quit,
    ] {
        let mut session = make();
        assert!(session.on_lock_event(&event));
        assert!(!session.is_unlocked(now));
    }
    let mut session = make();
    assert!(!session.on_lock_event(&LockEvent::PhoneRemoved {
        device_id: "p2".to_owned()
    }));
    assert!(session.is_unlocked(now));
    assert!(session.on_lock_event(&LockEvent::PhoneRemoved {
        device_id: "p1".to_owned()
    }));
    assert!(!session.is_unlocked(now));
    let mut session = make();
    session.lock_now();
    assert!(!session.is_unlocked(now));
    assert!(!format!("{session:?}").contains("VaultKey"));
}
