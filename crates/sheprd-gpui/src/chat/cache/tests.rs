use super::*;
use sheprd_chat_protocol::{Entry, EntryId, EntryKind, Status};

fn sample_transcript(agent: &str, text: &str) -> Transcript {
    let mut transcript = Transcript::new(agent);
    transcript.status = Status::Idle;
    transcript.entries.push(Entry {
        id: EntryId(1),
        kind: EntryKind::Agent {
            text: text.to_owned(),
        },
    });
    transcript
}

fn sample_cursor(epoch: u128, seq: u64) -> Cursor {
    Cursor {
        epoch: uuid::Uuid::from_u128(epoch),
        seq,
    }
}

fn cached(epoch: u128, seq: u64, text: &str, history_loaded: bool) -> CachedTranscript {
    CachedTranscript {
        cursor: sample_cursor(epoch, seq),
        transcript: sample_transcript("Claude", text),
        history_loaded,
    }
}

#[test]
fn roundtrip_save_and_load_preserves_cursor_transcript_and_history_flag_with_private_modes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("transcripts");
    let store = Store::new(root.clone(), Limits::default());
    let key = Key::from_parts(
        &Route::Ssh("penso@studio".into()),
        "0123456789abcdef0123456789abcdef",
    );
    let item = cached(42, 7, "Hello cached world", true);

    store.save(&key, &item).unwrap();
    let loaded = store.load(&key).expect("cached transcript");
    assert_eq!(loaded, item);

    // No lingering temp files after atomic rename.
    let names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec![key.file_name()]);

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
        assert_eq!(
            fs::metadata(root.join(key.file_name())).unwrap().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn canonical_keys_isolate_routes_and_sanitize_host_names() {
    let endpoint = "0123456789abcdef0123456789abcdef";
    let local = Key::from_parts(&Route::Local, endpoint);
    let ssh_a = Key::from_parts(&Route::Ssh("user@host-a".into()), endpoint);
    let ssh_b = Key::from_parts(&Route::Ssh("user@host-b".into()), endpoint);
    let hostile = Key::from_parts(&Route::Ssh("../../../etc/passwd\0:evil".into()), endpoint);
    let wsl = Key::from_parts(
        &Route::Remote(ConnectTarget::Wsl {
            distro: "Ubuntu".into(),
            session: "default".into(),
        }),
        endpoint,
    );

    let keys = [&local, &ssh_a, &ssh_b, &hostile, &wsl];
    for (i, a) in keys.iter().enumerate() {
        let name = a.file_name();
        assert_eq!(name.len(), 70);
        assert!(name.ends_with(".cache"));
        assert!(
            name[..64]
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "unsafe filename: {name}"
        );
        for (j, b) in keys.iter().enumerate() {
            if i != j {
                assert_ne!(a, b);
            }
        }
    }
}

#[test]
fn corrupt_wrong_version_and_mismatched_key_files_fall_back_gracefully() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let store = Store::new(root.clone(), Limits::default());
    let key = Key::from_parts(&Route::Local, "0123456789abcdef0123456789abcdef");
    let other_key = Key::from_parts(&Route::Local, "fedcba9876543210fedcba9876543210");
    let path = root.join(key.file_name());

    // Seed once so the private directory exists.
    store.save(&key, &cached(1, 0, "ok", false)).unwrap();

    // 1. Random garbage bytes.
    fs::write(&path, b"not a valid cache file").unwrap();
    assert!(store.load(&key).is_none());
    assert!(!path.exists(), "corrupt file should be cleaned up");

    // 2. Valid magic but corrupt gzip payload.
    let mut bad_gz = MAGIC.to_vec();
    bad_gz.extend_from_slice(b"\x1f\x8bcorrupt");
    fs::write(&path, &bad_gz).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(store.load(&key).is_none());
    assert!(!path.exists());

    // 3. Valid gzip JSON with wrong key hash (file copied from another key).
    store
        .save(&other_key, &cached(2, 1, "other", false))
        .unwrap();
    fs::copy(root.join(other_key.file_name()), &path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(store.load(&key).is_none());
    assert!(!path.exists());

    // 4. Symlink target is refused without following.
    #[cfg(unix)]
    {
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, b"secret").unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(store.load(&key).is_none());
        assert_eq!(fs::read(&outside).unwrap(), b"secret");
    }
}

#[test]
fn per_file_limit_skips_oversized_single_entry_and_removes_stale_copy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let store = Store::new(
        root,
        Limits {
            max_file_bytes: 512,
            max_decompressed_bytes: 64 * 1024,
            max_cache_bytes: 4096,
            max_cache_files: 16,
        },
    );
    let key = Key::from_parts(&Route::Local, "0123456789abcdef0123456789abcdef");

    store.save(&key, &cached(1, 0, "small", false)).unwrap();
    assert!(store.load(&key).is_some());

    // High-entropy single entry that compresses well above 512 bytes.
    let big: String = (0..2000)
        .map(|i| format!("{:08x}", (i as u32).wrapping_mul(2_654_435_761)))
        .collect();
    store.save(&key, &cached(1, 1, &big, false)).unwrap();
    assert!(
        store.load(&key).is_none(),
        "oversized entry must not leave stale copy behind"
    );
}

#[test]
fn uncompressed_limit_trims_oldest_entries_so_saved_cache_always_loads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    // Highly compressible entries: compresses well under max_file_bytes (64 KiB),
    // yet total uncompressed JSON exceeds max_decompressed_bytes (4 KiB).
    let store = Store::new(
        root,
        Limits {
            max_file_bytes: 64 * 1024,
            max_decompressed_bytes: 4 * 1024,
            max_cache_bytes: 1024 * 1024,
            max_cache_files: 16,
        },
    );
    let key = Key::from_parts(
        &Route::Ssh("penso@studio".into()),
        "0123456789abcdef0123456789abcdef",
    );
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    for i in 1..=20u64 {
        transcript.entries.push(Entry {
            id: EntryId(i),
            kind: EntryKind::Agent {
                text: format!("entry-{i}: {}", "a".repeat(400)),
            },
        });
    }
    let item = CachedTranscript {
        cursor: sample_cursor(5, 20),
        transcript,
        history_loaded: true,
    };

    store.save(&key, &item).unwrap();
    let loaded = store
        .load(&key)
        .expect("trimmed cache entry must stay within decode limit and load cleanly");
    assert_eq!(loaded.cursor, sample_cursor(5, 20));
    assert!(loaded.transcript.truncated);
    assert!(!loaded.history_loaded);
    assert!(!loaded.transcript.entries.is_empty());
    assert!(loaded.transcript.entries.len() < 20);
    // Kept entries are the most recent tail ending at EntryId(20).
    assert_eq!(loaded.transcript.entries.last().unwrap().id, EntryId(20));
}

#[test]
fn lru_eviction_enforces_total_byte_and_file_count_caps() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let store = Store::new(
        root.clone(),
        Limits {
            max_file_bytes: 64 * 1024,
            max_decompressed_bytes: 256 * 1024,
            max_cache_bytes: 64 * 1024,
            max_cache_files: 2,
        },
    );
    let k1 = Key::from_parts(&Route::Local, "00000000000000000000000000000001");
    let k2 = Key::from_parts(&Route::Local, "00000000000000000000000000000002");
    let k3 = Key::from_parts(&Route::Local, "00000000000000000000000000000003");

    store.save(&k1, &cached(1, 1, "one", false)).unwrap();
    // Make k1 strictly older than k2, then load k1 so k2 becomes the oldest.
    let old = SystemTime::now() - Duration::from_secs(600);
    let mid = SystemTime::now() - Duration::from_secs(300);
    OpenOptions::new()
        .write(true)
        .open(root.join(k1.file_name()))
        .unwrap()
        .set_modified(old)
        .unwrap();

    store.save(&k2, &cached(2, 1, "two", false)).unwrap();
    OpenOptions::new()
        .write(true)
        .open(root.join(k2.file_name()))
        .unwrap()
        .set_modified(mid)
        .unwrap();

    // Reading k1 touches its mtime, making k2 the LRU entry.
    assert!(store.load(&k1).is_some());

    // Saving k3 exceeds max_cache_files (2), so k2 must be evicted while k1 and k3 remain.
    store.save(&k3, &cached(3, 1, "three", false)).unwrap();

    assert!(store.load(&k2).is_none(), "LRU entry k2 should be evicted");
    assert!(store.load(&k1).is_some(), "recently read k1 should stay");
    assert!(store.load(&k3).is_some(), "newly written k3 should stay");
}

#[test]
fn byte_cap_evicts_oldest_entries_until_within_budget() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let probe_store = Store::new(root.clone(), Limits::default());
    let k1 = Key::from_parts(&Route::Local, "10000000000000000000000000000001");
    let k2 = Key::from_parts(&Route::Local, "10000000000000000000000000000002");
    let k3 = Key::from_parts(&Route::Local, "10000000000000000000000000000003");
    let payload: String = (0..128)
        .map(|i| format!("{:08x}", (i as u32).wrapping_mul(1_597_334_677)))
        .collect();
    probe_store
        .save(&k1, &cached(1, 0, &payload, false))
        .unwrap();
    let one_size = fs::metadata(root.join(k1.file_name())).unwrap().len();

    // Cap total bytes to fit roughly 2 files, not 3.
    let store = Store::new(
        root.clone(),
        Limits {
            max_file_bytes: one_size * 4,
            max_decompressed_bytes: 256 * 1024,
            max_cache_bytes: one_size * 2 + 16,
            max_cache_files: 32,
        },
    );
    OpenOptions::new()
        .write(true)
        .open(root.join(k1.file_name()))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(600))
        .unwrap();
    store.save(&k2, &cached(2, 0, &payload, false)).unwrap();
    OpenOptions::new()
        .write(true)
        .open(root.join(k2.file_name()))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(300))
        .unwrap();
    store.save(&k3, &cached(3, 0, &payload, false)).unwrap();

    assert!(store.load(&k1).is_none());
    assert!(store.load(&k2).is_some());
    assert!(store.load(&k3).is_some());
}

#[test]
fn async_writer_coalesces_updates_and_flushes_on_finish() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let mut cache = TranscriptCache::in_dir(root, Limits::default());
    let key = Key::from_parts(
        &Route::Ssh("penso@studio".into()),
        "abcdef0123456789abcdef0123456789",
    );
    let writer = cache.writer.as_ref().unwrap();
    writer.enqueue(key.clone(), cached(9, 1, "first", false));
    writer.enqueue(key.clone(), cached(9, 2, "latest", true));
    cache.finish();

    let loaded = cache.store.as_ref().unwrap().load(&key).unwrap();
    assert_eq!(loaded.cursor, sample_cursor(9, 2));
    assert_eq!(loaded.transcript.entries[0].kind.text(), Some("latest"));
    assert!(loaded.history_loaded);
}

#[test]
fn a_secondary_reads_the_cache_but_never_writes_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let key = Key::from_parts(
        &Route::Ssh("penso@studio".into()),
        "abcdef0123456789abcdef0123456789",
    );
    Store::new(root.clone(), Limits::default())
        .save(&key, &cached(9, 1, "primary", true))
        .unwrap();

    let cache = TranscriptCache::read_only(root, Limits::default());
    assert!(cache.writer.is_none(), "saves go nowhere");
    let loaded = cache.store.as_ref().unwrap().load(&key).unwrap();
    assert_eq!(loaded.transcript.entries[0].kind.text(), Some("primary"));
}
