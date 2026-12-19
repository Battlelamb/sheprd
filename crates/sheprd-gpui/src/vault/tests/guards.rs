//! The vault's guards: presence before any unwrap, no overwrite on add or
//! rename, and lock events that end the window and hide a revealed value.

use super::{backend, backend_with, new_entry};
use crate::vault::{DesktopVault, error::Error, keys::Slot, unlockers::TestPresence};
use secrecy::{ExposeSecret as _, SecretString};
use sheprd_credentials::vault::{LockEvent, Presence, Scope, UnlockDuration};
use std::time::Instant;

#[test]
fn unlock_fails_closed_without_confirmed_presence() {
    // No authenticator: the first unlock makes no key and writes nothing.
    let denied = TestPresence::denied();
    let (_dir, backend) = backend_with(denied.clone());
    assert!(matches!(
        backend.unlock(),
        Err(Error::AuthenticatorRequired)
    ));
    assert_eq!(denied.calls(), 1);
    assert!(backend.snapshot().unwrap().methods.is_empty());

    // A vault made with presence cannot reopen without it.
    let granted = TestPresence::granted();
    let (_dir, backend) = backend_with(granted.clone());
    let key = backend.unlock().unwrap();
    assert_eq!(granted.calls(), 1);
    backend
        .put(
            &key,
            new_entry("TOKEN", Scope::default()),
            Some(SecretString::from("value")),
            None,
            1,
        )
        .unwrap();
    let dir = backend.dir().to_path_buf();
    drop(backend);
    let keys = crate::vault::keys::MemorySource::default();
    let reopened = crate::vault::backend::Backend::new(dir, Box::new(keys), TestPresence::denied());
    assert!(matches!(
        reopened.unlock(),
        Err(Error::AuthenticatorRequired)
    ));

    // A software-only answer, or presence not given, never unwraps either.
    for presence in [
        Presence {
            user_present: true,
            hardware_backed: false,
        },
        Presence {
            user_present: false,
            hardware_backed: true,
        },
    ] {
        let (_dir, backend) = backend_with(TestPresence::reporting(presence));
        assert!(backend.unlock().is_err(), "{presence:?}");
        assert!(backend.snapshot().unwrap().methods.is_empty());
    }
}

#[test]
fn a_refused_presence_check_never_reads_the_unlock_secret() {
    use crate::vault::keys::KeySource;
    struct Counting(
        crate::vault::keys::MemorySource,
        std::sync::atomic::AtomicUsize,
    );
    impl KeySource for Counting {
        fn read(&self, slot: Slot) -> crate::vault::error::Result<Option<SecretString>> {
            if slot == Slot::Unlock {
                self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            self.0.read(slot)
        }
        fn write(&self, slot: Slot, value: &SecretString) -> crate::vault::error::Result<()> {
            self.0.write(slot, value)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let keys = std::sync::Arc::new(Counting(
        crate::vault::keys::MemorySource::default(),
        std::sync::atomic::AtomicUsize::new(0),
    ));
    struct Shared(std::sync::Arc<Counting>);
    impl KeySource for Shared {
        fn read(&self, slot: Slot) -> crate::vault::error::Result<Option<SecretString>> {
            self.0.read(slot)
        }
        fn write(&self, slot: Slot, value: &SecretString) -> crate::vault::error::Result<()> {
            self.0.write(slot, value)
        }
    }
    let path = dir.path().join("vault");
    let made = crate::vault::backend::Backend::new(
        path.clone(),
        Box::new(Shared(keys.clone())),
        TestPresence::granted(),
    );
    made.unlock().unwrap();
    let before = keys.1.load(std::sync::atomic::Ordering::SeqCst);
    let refused = crate::vault::backend::Backend::new(
        path,
        Box::new(Shared(keys.clone())),
        TestPresence::denied(),
    );
    assert!(refused.unlock().is_err());
    assert_eq!(keys.1.load(std::sync::atomic::Ordering::SeqCst), before);
}

#[test]
fn adding_or_renaming_never_overwrites_another_secret() {
    let (_dir, backend) = backend();
    let key = backend.unlock().unwrap();
    let put = |name: &str, value: &str, previous: Option<&str>| {
        backend.put(
            &key,
            new_entry(name, Scope::default()),
            Some(SecretString::from(value.to_owned())),
            previous,
            1,
        )
    };
    let first = put("FIRST", "one", None).unwrap();
    put("SECOND", "two", None).unwrap();

    // Adding under a taken name.
    assert!(matches!(
        put("FIRST", "clobber", None),
        Err(Error::DuplicateName { name }) if name == "FIRST"
    ));
    // Renaming onto a taken name.
    assert!(matches!(
        put("SECOND", "clobber", Some("FIRST")),
        Err(Error::DuplicateName { name }) if name == "SECOND"
    ));
    for (name, value) in [("FIRST", "one"), ("SECOND", "two")] {
        assert_eq!(backend.reveal(&key, name).unwrap().expose_secret(), value);
    }

    // A rename keeps the entry's id; an edit under its own name is fine.
    let renamed = backend
        .put(
            &key,
            new_entry("THIRD", Scope::default()),
            None,
            Some("FIRST"),
            2,
        )
        .unwrap();
    assert_eq!(renamed.id, first.id);
    assert_eq!(
        backend.reveal(&key, "THIRD").unwrap().expose_secret(),
        "one"
    );
    assert!(backend.find("FIRST").unwrap().is_none());
    assert_eq!(backend.snapshot().unwrap().entries.len(), 2);
    put("THIRD", "three", Some("THIRD")).unwrap();
    assert!(matches!(
        put("X", "x", Some("GONE")),
        Err(Error::Missing { name }) if name == "GONE"
    ));
}

/// Unlocks for ten minutes and reveals `TOKEN`.
fn unlock_and_reveal(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| assert!(DesktopVault::unlock(cx, UnlockDuration::TenMinutes)));
    cx.run_until_parked();
    cx.update(|cx| assert!(DesktopVault::reveal(cx, "TOKEN".to_owned())));
    cx.run_until_parked();
    cx.update(|cx| {
        let vault = DesktopVault::get(cx).unwrap();
        assert!(vault.is_unlocked(Instant::now()));
        assert!(vault.revealed("TOKEN", Instant::now()).is_some());
    });
}

#[gpui::test]
fn lock_events_end_the_window_and_hide_the_revealed_value(cx: &mut gpui::TestAppContext) {
    let (_dir, backend) = backend();
    cx.update(|cx| DesktopVault::install_with(backend, cx));
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(DesktopVault::save(
            cx,
            new_entry("TOKEN", Scope::default()),
            Some(SecretString::from("secret")),
            None,
            |_| {},
        ));
    });
    cx.run_until_parked();
    for event in [
        LockEvent::ScreenLocked,
        LockEvent::Sleep,
        LockEvent::UserSwitched,
        LockEvent::Quit,
    ] {
        unlock_and_reveal(cx);
        cx.update(|cx| {
            DesktopVault::on_lock_event(cx, &event);
            let vault = DesktopVault::get(cx).unwrap();
            assert!(!vault.is_unlocked(Instant::now()), "{event:?}");
            assert!(
                vault.revealed("TOKEN", Instant::now()).is_none(),
                "{event:?}"
            );
            assert!(!vault.holds_secret(Instant::now()), "{event:?}");
        });
    }

    // A phone that granted nothing leaves the keyring's window open, but
    // the revealed value still hides.
    unlock_and_reveal(cx);
    cx.update(|cx| {
        DesktopVault::phones_removed(cx, &["phone".to_owned()], &[]);
        let vault = DesktopVault::get(cx).unwrap();
        assert!(vault.is_unlocked(Instant::now()));
        assert!(vault.revealed("TOKEN", Instant::now()).is_none());
        // Nothing left the fleet: nothing changes.
        DesktopVault::phones_removed(cx, &["phone".to_owned()], &["phone".to_owned()]);
        assert!(DesktopVault::get(cx).unwrap().is_unlocked(Instant::now()));
    });
}
