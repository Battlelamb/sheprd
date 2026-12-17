use super::*;

#[test]
fn boot_id_trims_and_validates() {
    let id = BootId::new("  550e8400-e29b-41d4-a716-446655440000\n").unwrap();
    assert_eq!(id.as_str(), "550e8400-e29b-41d4-a716-446655440000");
    assert_eq!(id.to_string(), "550e8400-e29b-41d4-a716-446655440000");

    assert!(matches!(BootId::new(""), Err(Error::InvalidBootId)));
    assert!(matches!(BootId::new("   \n\t "), Err(Error::InvalidBootId)));
    assert!(matches!(
        BootId::new("two words"),
        Err(Error::InvalidBootId)
    ));
    assert!(matches!(
        BootId::new("bad\x00byte"),
        Err(Error::InvalidBootId)
    ));
    assert!(matches!(
        BootId::new("a".repeat(MAX_BOOT_ID + 1)),
        Err(Error::InvalidBootId)
    ));
}

#[test]
fn boot_id_json_roundtrip_and_rejects_invalid() {
    let id = BootId::new("boot-1234").unwrap();
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(json, "\"boot-1234\"");
    let decoded: BootId = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, id);

    let bad: std::result::Result<BootId, _> = serde_json::from_str("\"\"");
    assert!(bad.is_err());
}

#[test]
fn read_boot_id_file_parses_trimmed_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("boot_id");
    std::fs::write(&path, "2d4f0c6a-8b93-4e89-9a0b-f36e3b9f5144\n").unwrap();
    let id = read_boot_id_file(&path).unwrap();
    assert_eq!(id.as_str(), "2d4f0c6a-8b93-4e89-9a0b-f36e3b9f5144");
}

#[test]
fn parse_sysctl_output_handles_success_and_failure() {
    let id = parse_sysctl_output(b"F4E2D1C0-1234-5678-9ABC-DEF012345678\n", true, Some(0)).unwrap();
    assert_eq!(id.as_str(), "F4E2D1C0-1234-5678-9ABC-DEF012345678");

    let err = parse_sysctl_output(b"", false, Some(1)).unwrap_err();
    assert!(matches!(err, Error::BootIdCommand { status: Some(1) }));

    let bad_utf8 = parse_sysctl_output(&[0xff, 0xfe], true, Some(0)).unwrap_err();
    assert!(matches!(bad_utf8, Error::InvalidBootId));
}

#[test]
fn current_boot_id_succeeds_and_is_stable() {
    let first = current_boot_id().unwrap();
    let second = current_boot_id().unwrap();
    assert_eq!(first, second);
    assert!(!first.as_str().is_empty());
}

#[test]
fn random_boot_id_is_unique_and_valid() {
    let a = BootId::random();
    let b = BootId::random();
    assert_ne!(a, b);
    assert_eq!(BootId::new(a.as_str()).unwrap(), a);
}

#[test]
fn error_preserves_sources_and_diagnostics() {
    use std::error::Error as _;

    let io_err = Error::from(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "denied",
    ));
    assert!(io_err.source().is_some());
    assert!(io_err.to_string().contains("denied"));

    let schema_err = Error::NewerSchema { found: 9, known: 1 };
    assert!(schema_err.to_string().contains('9'));
}

#[test]
fn volatile_boot_id_reuses_valid_existing_value_without_writing() {
    use std::cell::Cell;

    assert_eq!(WINDOWS_VOLATILE_ENV_KEY, "Volatile Environment");
    assert_eq!(WINDOWS_BOOT_ID_VALUE, "SHEPRD_BOOT_ID");

    let writes = Cell::new(0usize);
    let id = resolve_volatile_boot_id(
        || Ok(Some("  win-boot-1234\r\n".to_owned())),
        |_| {
            writes.set(writes.get() + 1);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(id.as_str(), "win-boot-1234");
    assert_eq!(writes.get(), 0);
}

#[test]
fn volatile_boot_id_creates_and_persists_when_missing_or_corrupt() {
    use std::cell::RefCell;

    let store: RefCell<Option<String>> = RefCell::new(None);
    let created = resolve_volatile_boot_id(
        || Ok(store.borrow().clone()),
        |value| {
            *store.borrow_mut() = Some(value.to_owned());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(store.borrow().as_deref(), Some(created.as_str()));

    // A second call returns the persisted boot ID unchanged.
    let reused = resolve_volatile_boot_id(
        || Ok(store.borrow().clone()),
        |_| panic!("should not rewrite a valid volatile boot id"),
    )
    .unwrap();
    assert_eq!(reused, created);

    // A corrupted/whitespace value is replaced with a fresh valid boot ID.
    *store.borrow_mut() = Some("   bad value with spaces\x00".to_owned());
    let healed = resolve_volatile_boot_id(
        || Ok(store.borrow().clone()),
        |value| {
            *store.borrow_mut() = Some(value.to_owned());
            Ok(())
        },
    )
    .unwrap();
    assert_ne!(healed, created);
    assert_eq!(store.borrow().as_deref(), Some(healed.as_str()));
}

#[test]
fn volatile_boot_id_locked_serializes_concurrent_callers_to_one_id() {
    use std::sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    let dir = tempfile::tempdir().unwrap();
    let lock_path = dir.path().join("nested").join("boot_id.lock");
    let shared_reg: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let writes = Arc::new(AtomicUsize::new(0));
    let threads = 8usize;
    let barrier = Arc::new(Barrier::new(threads));

    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let lock_path = lock_path.clone();
            let shared_reg = Arc::clone(&shared_reg);
            let writes = Arc::clone(&writes);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                resolve_volatile_boot_id_locked(
                    &lock_path,
                    || Ok(shared_reg.lock().unwrap().clone()),
                    |value| {
                        // Small sleep magnifies any missing lock window.
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        writes.fetch_add(1, Ordering::SeqCst);
                        *shared_reg.lock().unwrap() = Some(value.to_owned());
                        Ok(())
                    },
                )
                .unwrap()
            })
        })
        .collect();

    let results: Vec<BootId> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let first = &results[0];
    assert!(results.iter().all(|id| id == first));
    assert_eq!(writes.load(Ordering::SeqCst), 1);
}

#[test]
fn volatile_boot_id_propagates_read_and_write_errors() {
    let read_err = resolve_volatile_boot_id(
        || {
            Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "access denied",
            )))
        },
        |_| panic!("must not write after a hard read failure"),
    )
    .unwrap_err();
    assert!(read_err.to_string().contains("access denied"));

    let write_err = resolve_volatile_boot_id(
        || Ok(None),
        |_| {
            Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "readonly key",
            )))
        },
    )
    .unwrap_err();
    assert!(write_err.to_string().contains("readonly key"));
}

#[test]
fn cached_or_init_returns_single_winning_value_under_concurrency() {
    use std::sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    let cache = Arc::new(OnceLock::new());
    let lock = Arc::new(Mutex::new(()));
    let calls = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(8));

    let handles: Vec<_> = (0..8)
        .map(|_| {
            let cache = Arc::clone(&cache);
            let lock = Arc::clone(&lock);
            let calls = Arc::clone(&calls);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                cached_or_init(&cache, &lock, || {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(BootId::random())
                })
                .unwrap()
            })
        })
        .collect();

    let results: Vec<BootId> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for id in &results[1..] {
        assert_eq!(id, &results[0]);
    }
}

#[test]
fn boot_id_lock_acquires_and_releases_exclusively() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = dir.path().join("nested").join("boot_id.lock");

    let first = BootIdLock::acquire(&lock_path).unwrap();
    drop(first);
    let second = BootIdLock::acquire(&lock_path).unwrap();
    drop(second);
}
