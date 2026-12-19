use super::{
    DesktopVault, ScopeChoice, ScopeSummary, SyncBadge,
    backend::Backend,
    clipboard::{Clipboard, paste_once},
    keys::MemorySource,
    matching::{find_match, normalize_repository, scope_allows},
    session::{Lock, REVEAL_FOR, Revealed},
};
use secrecy::{ExposeSecret as _, SecretString};
use sheprd_credentials::vault::{
    CredentialOrigin, Entry, LockEvent, NewEntry, Scope, SyncMode, UNLOCK_WINDOW, UnlockDuration,
    UnlockMethod, VaultKey,
};
use std::time::{Duration, Instant};

mod guards;

fn backend() -> (tempfile::TempDir, Backend) {
    backend_with(super::unlockers::TestPresence::granted())
}

fn backend_with(
    presence: std::sync::Arc<dyn super::unlockers::PresenceAuthenticator>,
) -> (tempfile::TempDir, Backend) {
    let dir = tempfile::tempdir().unwrap();
    let backend = Backend::new(
        dir.path().join("vault"),
        Box::new(MemorySource::default()),
        presence,
    );
    (dir, backend)
}

fn new_entry(name: &str, scope: Scope) -> NewEntry {
    NewEntry {
        name: name.to_owned(),
        label: format!("{name} label"),
        scope,
        ..NewEntry::default()
    }
}

fn entry(name: &str, scope: Scope, origin: CredentialOrigin) -> Entry {
    Entry {
        id: format!("id-{name}"),
        name: name.to_owned(),
        label: String::new(),
        note: String::new(),
        scope,
        default_destination: None,
        created: 1,
        updated: 1,
        sealed: String::new(),
        origin,
        sync: SyncMode::default(),
        deliveries: Vec::new(),
    }
}

#[test]
fn a_new_vault_lists_nothing_and_has_no_unlock_method() {
    let (_dir, backend) = backend();
    let snapshot = backend.snapshot().unwrap();
    assert!(snapshot.entries.is_empty());
    assert!(snapshot.pending.is_empty());
    assert!(snapshot.methods.is_empty());
    assert!(!snapshot.device.is_empty());
    // The device id stays the same.
    assert_eq!(backend.snapshot().unwrap().device, snapshot.device);
}

#[test]
fn the_list_reads_while_locked_and_carries_no_sealed_value() {
    let (_dir, backend) = backend();
    let key = backend.unlock().unwrap();
    let secret = SecretString::from("sk-test-123");
    backend
        .put(
            &key,
            new_entry("OPENAI_API_KEY", Scope::default()),
            Some(secret),
            None,
            10,
        )
        .unwrap();
    drop(key);
    let snapshot = backend.snapshot().unwrap();
    assert_eq!(snapshot.entries.len(), 1);
    assert_eq!(snapshot.entries[0].name, "OPENAI_API_KEY");
    assert_eq!(snapshot.entries[0].label, "OPENAI_API_KEY label");
    assert!(snapshot.entries[0].sealed.is_empty());
    assert_eq!(snapshot.methods, vec![UnlockMethod::PlatformKeyring]);
    let on_disk = std::fs::read(backend.dir().join("records.enc")).unwrap();
    assert!(!on_disk.windows(11).any(|w| w == b"sk-test-123"));
}

#[test]
fn every_unlock_opens_the_same_key() {
    let (_dir, backend) = backend();
    let first = backend.unlock().unwrap();
    let second = backend.unlock().unwrap();
    assert_eq!(first.expose(), second.expose());
    let value = SecretString::from("value");
    backend
        .put(
            &first,
            new_entry("TOKEN", Scope::default()),
            Some(value),
            None,
            1,
        )
        .unwrap();
    assert_eq!(
        backend.reveal(&second, "TOKEN").unwrap().expose_secret(),
        "value"
    );
}

#[test]
fn an_edit_without_a_value_keeps_it_and_a_rename_moves_it() {
    let (_dir, backend) = backend();
    let key = backend.unlock().unwrap();
    backend
        .put(
            &key,
            new_entry("OLD_NAME", Scope::default()),
            Some(SecretString::from("kept")),
            None,
            1,
        )
        .unwrap();
    let mut edited = new_entry("NEW_NAME", Scope::default());
    edited.note = "rotated monthly".to_owned();
    backend
        .put(&key, edited, None, Some("OLD_NAME"), 2)
        .unwrap();
    let snapshot = backend.snapshot().unwrap();
    let names: Vec<_> = snapshot.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["NEW_NAME"]);
    assert_eq!(snapshot.entries[0].note, "rotated monthly");
    assert_eq!(
        backend.reveal(&key, "NEW_NAME").unwrap().expose_secret(),
        "kept"
    );
    assert!(backend.remove("NEW_NAME").unwrap());
    assert!(backend.snapshot().unwrap().entries.is_empty());
}

#[test]
fn sheprd_credentials_saved_while_locked_are_absorbed_at_unlock() {
    let (_dir, backend) = backend();
    // The recipient key is made on the first unlock.
    drop(backend.unlock().unwrap());
    backend
        .store()
        .unwrap()
        .enqueue_pending(
            "GH_TOKEN",
            &SecretString::from("gho_abc"),
            CredentialOrigin::Sheprd {
                feature: "github".to_owned(),
                account: "me".to_owned(),
            },
            Scope::default(),
            5,
        )
        .unwrap();
    assert_eq!(backend.snapshot().unwrap().pending, ["GH_TOKEN"]);
    let key = backend.unlock().unwrap();
    let absorbed = backend.absorb(&key, 6).unwrap();
    assert_eq!(absorbed.added, ["GH_TOKEN"]);
    let snapshot = backend.snapshot().unwrap();
    assert!(snapshot.pending.is_empty());
    assert_eq!(snapshot.entries[0].name, "GH_TOKEN");
}

#[test]
fn an_unlock_window_lasts_ten_minutes_and_lock_now_ends_it() {
    let now = Instant::now();
    let mut lock = Lock::default();
    lock.grant(
        VaultKey::generate().unwrap(),
        UnlockDuration::TenMinutes,
        now,
    );
    assert!(lock.is_unlocked(now));
    assert_eq!(lock.remaining_secs(now), Some(600));
    assert_eq!(
        lock.remaining_secs(now + Duration::from_millis(1_500)),
        Some(599)
    );
    assert!(lock.key(now + Duration::from_secs(60)).is_some());
    assert!(lock.is_unlocked(now + Duration::from_secs(60)));
    let after = now + UNLOCK_WINDOW;
    assert!(!lock.is_unlocked(after));
    assert!(lock.key(after).is_none());
    assert!(!lock.expire(after));

    lock.grant(
        VaultKey::generate().unwrap(),
        UnlockDuration::TenMinutes,
        now,
    );
    lock.lock_now();
    assert!(!lock.is_unlocked(now));
    assert!(lock.key(now).is_none());

    lock.grant(
        VaultKey::generate().unwrap(),
        UnlockDuration::TenMinutes,
        now,
    );
    assert!(lock.expire(after));
    assert!(lock.remaining_secs(after).is_none());
}

#[test]
fn a_one_time_unlock_keeps_no_key() {
    let now = Instant::now();
    let mut lock = Lock::default();
    lock.grant(VaultKey::generate().unwrap(), UnlockDuration::JustOnce, now);
    assert!(!lock.is_unlocked(now));
    assert!(lock.key(now).is_none());
}

#[test]
fn lock_events_end_the_window() {
    let now = Instant::now();
    for event in [
        LockEvent::ScreenLocked,
        LockEvent::Sleep,
        LockEvent::UserSwitched,
        LockEvent::Quit,
    ] {
        let mut lock = Lock::default();
        lock.grant(
            VaultKey::generate().unwrap(),
            UnlockDuration::TenMinutes,
            now,
        );
        assert!(lock.on_lock_event(&event), "{event:?}");
        assert!(!lock.is_unlocked(now));
    }
    // A phone that did not grant the window leaves it open.
    let mut lock = Lock::default();
    lock.grant(
        VaultKey::generate().unwrap(),
        UnlockDuration::TenMinutes,
        now,
    );
    assert!(!lock.on_lock_event(&LockEvent::PhoneRemoved {
        device_id: "phone".to_owned()
    }));
    assert!(lock.is_unlocked(now));
}

#[test]
fn a_revealed_value_hides_after_thirty_seconds() {
    let now = Instant::now();
    let revealed = Revealed::new("TOKEN".to_owned(), SecretString::from("v"), now);
    assert!(revealed.visible(now));
    assert_eq!(revealed.remaining_secs(now), 30);
    assert!(revealed.visible(now + REVEAL_FOR - Duration::from_millis(1)));
    assert!(!revealed.visible(now + REVEAL_FOR));
    assert_eq!(revealed.remaining_secs(now + REVEAL_FOR), 0);
    assert!(!format!("{revealed:?}").contains("\"v\""));
}

#[test]
fn requests_match_by_key_computer_and_repository() {
    let repo = Scope {
        repositories: vec!["https://github.com/acme/app".to_owned()],
        ..Scope::only("mac")
    };
    let entries = vec![
        entry("ANY", Scope::default(), CredentialOrigin::User),
        entry("MAC_ONLY", Scope::only("mac"), CredentialOrigin::User),
        entry("REPO", repo, CredentialOrigin::User),
        entry(
            "OWN",
            Scope::default(),
            CredentialOrigin::Sheprd {
                feature: "github".to_owned(),
                account: "me".to_owned(),
            },
        ),
    ];
    let name = |key, computer, repository| {
        find_match(&entries, key, computer, repository).map(|e| e.name.as_str())
    };
    assert_eq!(name("ANY", "linux", None), Some("ANY"));
    assert_eq!(name("MAC_ONLY", "mac", None), Some("MAC_ONLY"));
    assert_eq!(name("MAC_ONLY", "linux", None), None);
    assert_eq!(name("REPO", "mac", None), None);
    assert_eq!(
        name("REPO", "mac", Some("git@github.com:Acme/app.git")),
        Some("REPO")
    );
    assert_eq!(
        name("REPO", "mac", Some("https://github.com/acme/other")),
        None
    );
    assert_eq!(
        name("REPO", "linux", Some("https://github.com/acme/app")),
        None
    );
    // Sheprd's own sign-ins are never offered to an agent.
    assert_eq!(name("OWN", "mac", None), None);
    assert_eq!(name("MISSING", "mac", None), None);
}

#[test]
fn any_computer_scope_covers_every_computer() {
    let scope = ScopeChoice::AnyComputer.scope("mac", "");
    assert!(scope_allows(&scope, "linux", None));
    assert_eq!(ScopeChoice::of(&scope), ScopeChoice::AnyComputer);
    assert_eq!(ScopeSummary::of(&scope, "mac"), ScopeSummary::AnyComputer);
    let only = ScopeChoice::ThisComputer.scope("mac", "");
    assert_eq!(ScopeSummary::of(&only, "mac"), ScopeSummary::ThisComputer);
    assert_eq!(ScopeSummary::of(&only, "linux"), ScopeSummary::Computers(1));
    let repos = ScopeChoice::Repositories.scope("mac", "github.com/a/b, git@gitlab.com:c/d.git");
    assert_eq!(
        repos.repositories,
        ["https://github.com/a/b", "https://gitlab.com/c/d"]
    );
    assert_eq!(ScopeChoice::of(&repos), ScopeChoice::Repositories);
    assert_eq!(
        ScopeSummary::of(&repos, "mac"),
        ScopeSummary::Repositories(2)
    );
    assert_eq!(
        ScopeSummary::of(&Scope::default(), "mac"),
        ScopeSummary::Anywhere
    );
}

#[test]
fn remotes_normalize_to_https_urls() {
    for (raw, want) in [
        (
            "https://github.com/Acme/App.git",
            "https://github.com/acme/app",
        ),
        ("git@github.com:acme/app.git", "https://github.com/acme/app"),
        (
            "ssh://git@github.com:22/acme/app",
            "https://github.com/acme/app",
        ),
        (
            "https://token@gitlab.com/g/s/r/",
            "https://gitlab.com/g/s/r",
        ),
        ("github.com/acme/app\n", "https://github.com/acme/app"),
    ] {
        assert_eq!(normalize_repository(raw).as_deref(), Some(want), "{raw}");
    }
    assert_eq!(normalize_repository("not a remote"), None);
    assert_eq!(normalize_repository("https://github.com"), None);
}

#[test]
fn sync_badges_name_the_lease_owner() {
    assert_eq!(SyncBadge::of(&SyncMode::Replicate), SyncBadge::Synced);
    assert_eq!(SyncBadge::of(&SyncMode::LocalOnly), SyncBadge::Local);
    assert_eq!(
        SyncBadge::of(&SyncMode::BrokeredLease {
            refresh_owner: "mac-mini".to_owned()
        }),
        SyncBadge::Leased("mac-mini".to_owned())
    );
}

#[derive(Default)]
struct FakeClipboard {
    text: Option<String>,
    cleared: usize,
}

impl Clipboard for FakeClipboard {
    fn read_text(&mut self) -> Option<String> {
        self.text.clone()
    }

    fn clear(&mut self) {
        self.text = Some(String::new());
        self.cleared += 1;
    }
}

#[test]
fn paste_once_clears_the_clipboard_after_reading() {
    let mut clipboard = FakeClipboard {
        text: Some("sk-live".to_owned()),
        cleared: 0,
    };
    assert_eq!(paste_once(&mut clipboard).as_deref(), Some("sk-live"));
    assert_eq!(clipboard.cleared, 1);
    assert_eq!(clipboard.text.as_deref(), Some(""));
    // The second paste finds nothing.
    assert_eq!(paste_once(&mut clipboard), None);
    let mut empty = FakeClipboard::default();
    assert_eq!(paste_once(&mut empty), None);
    assert_eq!(empty.cleared, 0);
}

#[gpui::test]
fn the_service_unlocks_for_a_window_saves_and_matches(cx: &mut gpui::TestAppContext) {
    let (_dir, backend) = backend();
    cx.update(|cx| DesktopVault::install_with(backend, cx));
    cx.run_until_parked();
    cx.update(|cx| {
        let vault = DesktopVault::get(cx).unwrap();
        assert!(vault.snapshot().unwrap().entries.is_empty());
        assert!(!vault.is_unlocked(Instant::now()));
        assert!(DesktopVault::unlock(cx, UnlockDuration::TenMinutes));
        // A second action waits for the first.
        assert!(!DesktopVault::delete(cx, "X".to_owned()));
        assert_eq!(
            DesktopVault::get(cx).unwrap().busy(),
            Some(super::Busy::Unlocking)
        );
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let vault = DesktopVault::get(cx).unwrap();
        assert!(vault.is_unlocked(Instant::now()));
        assert!(vault.remaining_secs(Instant::now()).unwrap() > 590);
        assert_eq!(vault.busy(), None);
        assert!(DesktopVault::save(
            cx,
            new_entry("STRIPE_KEY", Scope::default()),
            Some(SecretString::from("sk_test")),
            None,
            |_| {},
        ));
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(
            DesktopVault::matching(cx, "STRIPE_KEY", None).as_deref(),
            Some("STRIPE_KEY")
        );
        assert_eq!(DesktopVault::matching(cx, "OTHER", None), None);
        assert!(DesktopVault::reveal(cx, "STRIPE_KEY".to_owned()));
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let vault = DesktopVault::get(cx).unwrap();
        let (value, left) = vault.revealed("STRIPE_KEY", Instant::now()).unwrap();
        assert_eq!(value.expose_secret(), "sk_test");
        assert!(left <= 30);
        DesktopVault::lock_now(cx);
        let vault = DesktopVault::get(cx).unwrap();
        assert!(!vault.is_unlocked(Instant::now()));
        assert!(vault.revealed("STRIPE_KEY", Instant::now()).is_none());
    });
}

#[test]
fn concurrent_first_store_opens_write_one_metadata_key() {
    use super::keys::{KeySource, Slot};
    use std::sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    struct CountingKeys {
        inner: MemorySource,
        metadata_writes: AtomicUsize,
    }

    impl KeySource for CountingKeys {
        fn read(&self, slot: Slot) -> super::error::Result<Option<SecretString>> {
            self.inner.read(slot)
        }
        fn write(&self, slot: Slot, value: &SecretString) -> super::error::Result<()> {
            if slot == Slot::Metadata {
                self.metadata_writes.fetch_add(1, Ordering::SeqCst);
            }
            self.inner.write(slot, value)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(CountingKeys {
        inner: MemorySource::default(),
        metadata_writes: AtomicUsize::new(0),
    });
    struct SharedKeys(Arc<CountingKeys>);
    impl KeySource for SharedKeys {
        fn read(&self, slot: Slot) -> super::error::Result<Option<SecretString>> {
            self.0.read(slot)
        }
        fn write(&self, slot: Slot, value: &SecretString) -> super::error::Result<()> {
            self.0.write(slot, value)
        }
    }

    let backend = Arc::new(Backend::new(
        dir.path().to_path_buf(),
        Box::new(SharedKeys(Arc::clone(&keys))),
        super::unlockers::TestPresence::granted(),
    ));
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let backend = Arc::clone(&backend);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                backend.snapshot().unwrap().device
            })
        })
        .collect();
    let devices: Vec<String> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(keys.metadata_writes.load(Ordering::SeqCst), 1);
    assert!(devices.iter().all(|id| id == &devices[0]));
}
