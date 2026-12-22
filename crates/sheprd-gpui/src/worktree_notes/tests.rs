#![allow(clippy::unwrap_used)]
use super::*;

fn checkout(branch: &str) -> Checkout {
    Checkout {
        endpoint: "local".into(),
        repo_key: "/r/.git".into(),
        branch: branch.into(),
    }
}

#[test]
fn notes_are_one_bounded_line_of_safe_text() {
    assert_eq!(clean("  wait for\n\tthe FX PR  "), "wait for the FX PR");
    assert_eq!(clean("a\u{202e}b\u{0007}c"), "abc");
    assert_eq!(clean(" \n "), "");
    assert_eq!(
        clean(&"x".repeat(MAX_CHARS + 10)).chars().count(),
        MAX_CHARS
    );
}

#[test]
fn setting_replaces_moves_to_most_recent_and_empty_removes() {
    let mut notes = Notes::default();
    assert!(notes.set(checkout("feat"), "first"));
    assert!(notes.set(checkout("fix"), "second"));
    assert!(!notes.set(checkout("feat"), " first "), "unchanged text");
    assert!(notes.set(checkout("feat"), "edited"));
    assert_eq!(notes.get("local", "/r/.git", "feat"), Some("edited"));
    assert_eq!(notes.get("ssh:box", "/r/.git", "feat"), None);
    let order: Vec<_> = notes.recent().map(|note| note.text.as_str()).collect();
    assert_eq!(order, ["edited", "second"]);
    assert!(notes.set(checkout("feat"), "  \n"));
    assert_eq!(notes.get("local", "/r/.git", "feat"), None);
    assert!(!notes.set(checkout("absent"), ""), "nothing to remove");
}

#[test]
fn the_oldest_edits_go_first_beyond_the_bound() {
    let mut notes = Notes::default();
    for index in 0..MAX_NOTES + 3 {
        notes.set(checkout(&format!("b{index}")), "note");
    }
    assert_eq!(notes.recent().count(), MAX_NOTES);
    assert_eq!(notes.get("local", "/r/.git", "b0"), None);
    assert!(notes.get("local", "/r/.git", "b3").is_some());
}

#[test]
fn saved_notes_load_back_and_damaged_ones_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gpui").join(FILE);
    let mut notes = Notes::at(Some(path.clone()));
    notes.set(checkout("feat"), "remember me");
    notes.writer.take().unwrap().finish();
    let reopened = Notes::at(Some(path.clone()));
    assert_eq!(
        reopened.get("local", "/r/.git", "feat"),
        Some("remember me")
    );

    let unclean = br#"{"notes":[{"endpoint":"local","repo_key":"/r/.git","branch":"b","text":"two\nlines"}]}"#;
    assert!(parse(unclean).unwrap().notes.is_empty());
    let empty = br#"{"notes":[{"endpoint":"","repo_key":"/r/.git","branch":"b","text":"x"}]}"#;
    assert!(parse(empty).unwrap().notes.is_empty());
    std::fs::write(&path, b"{not json").unwrap();
    assert_eq!(Notes::at(Some(path)).recent().count(), 0);
}

#[test]
fn the_largest_collection_the_store_accepts_reads_back() {
    // Quotes double when escaped, and the text is all four-byte characters.
    let field = "\"".repeat(MAX_FIELD_BYTES);
    let mut notes = Notes::default();
    for index in 0..MAX_NOTES {
        let mut endpoint = field.clone();
        endpoint.replace_range(..8, &format!("{index:08}"));
        let checkout = Checkout {
            endpoint,
            repo_key: field.clone(),
            branch: field.clone(),
        };
        assert!(notes.set(checkout.clone(), &"\u{1F4DD}".repeat(MAX_CHARS)));
        assert!(notes.set_protected(checkout, true));
    }
    let bytes = serde_json::to_vec(&Saved {
        notes: notes.notes.clone(),
        protected: notes.protected.clone(),
    })
    .unwrap();
    assert!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "{} bytes",
        bytes.len()
    );
    let saved = parse(&bytes).unwrap();
    assert_eq!(saved.notes.len(), MAX_NOTES);
    assert_eq!(saved.protected.len(), MAX_PROTECTED);

    // A key too long to bound is refused rather than saved unreadable.
    let long = Checkout {
        branch: "b".repeat(MAX_FIELD_BYTES + 1),
        ..checkout("x")
    };
    let revision = notes.revision();
    assert!(!notes.set(long, "note"));
    assert_eq!(notes.revision(), revision);
}

#[test]
fn protection_is_per_checkout_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gpui").join(FILE);
    let mut notes = Notes::at(Some(path.clone()));
    assert!(notes.set_protected(checkout("keep"), true));
    assert!(
        !notes.set_protected(checkout("keep"), true),
        "already protected"
    );
    assert!(
        !notes.set_protected(checkout("other"), false),
        "nothing to lift"
    );
    assert!(notes.is_protected("local", "/r/.git", "keep"));
    assert!(!notes.is_protected("ssh:box", "/r/.git", "keep"));
    assert!(!notes.is_protected("local", "/r/.git", "other"));
    notes.writer.take().unwrap().finish();

    let mut reopened = Notes::at(Some(path.clone()));
    assert!(reopened.is_protected("local", "/r/.git", "keep"));
    assert!(reopened.set_protected(checkout("keep"), false));
    assert!(!reopened.is_protected("local", "/r/.git", "keep"));

    // Files from before protection existed still load.
    let old = br#"{"notes":[{"endpoint":"local","repo_key":"/r/.git","branch":"b","text":"x"}]}"#;
    assert!(parse(old).unwrap().protected.is_empty());
    // A damaged note or protection costs only itself, never the others.
    let damaged =
        br#"{"notes":[{"endpoint":"local","repo_key":"/r/.git","branch":"b","text":"two\nlines"}],
        "protected":[{"endpoint":"","repo_key":"/r/.git","branch":"b"},
                     {"endpoint":"local","repo_key":"/r/.git","branch":"keep"}]}"#;
    let saved = parse(damaged).unwrap();
    assert!(saved.notes.is_empty());
    assert_eq!(saved.protected, [checkout("keep")]);
}

#[test]
fn a_full_store_refuses_a_protection_rather_than_dropping_one() {
    let mut notes = Notes::default();
    for index in 0..MAX_PROTECTED {
        assert!(notes.set_protected(checkout(&format!("b{index}")), true));
    }
    let revision = notes.revision();
    assert!(!notes.set_protected(checkout("one-more"), true));
    assert_eq!(notes.revision(), revision);
    assert!(
        notes.is_protected("local", "/r/.git", "b0"),
        "the oldest stays"
    );
    assert!(!notes.is_protected("local", "/r/.git", "one-more"));
    // Lifting one makes room again.
    assert!(notes.set_protected(checkout("b0"), false));
    assert!(notes.set_protected(checkout("one-more"), true));
}
