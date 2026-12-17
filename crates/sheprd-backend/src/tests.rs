use super::*;

#[test]
fn a_size_needs_a_column_and_a_row() {
    assert_eq!(Size::new(0, 24), Err(Error::EmptySize));
    assert_eq!(Size::new(80, 0), Err(Error::EmptySize));
    assert_eq!(
        Size::new(MAX_SIDE + 1, 1),
        Err(Error::LargeSize {
            cols: MAX_SIDE + 1,
            rows: 1
        })
    );
    assert_eq!(
        Size::new(MAX_SIDE, MAX_SIDE),
        Err(Error::LargeSize {
            cols: MAX_SIDE,
            rows: MAX_SIDE
        })
    );
    let size = Size::new(80, 24).unwrap();
    assert_eq!((size.cols(), size.rows()), (80, 24));
}

#[test]
fn a_terminal_id_is_never_empty() {
    assert_eq!(TerminalId::new(""), Err(Error::EmptyTerminalId));
    let id = TerminalId::new("box/t7").unwrap();
    assert_eq!(id.as_str(), "box/t7");
    assert_eq!(id.to_string(), "box/t7");
}

#[test]
fn a_saved_terminal_id_is_checked_on_load() {
    let id: TerminalId = serde_json::from_str("\"box/t7\"").unwrap();
    assert_eq!(serde_json::to_string(&id).unwrap(), "\"box/t7\"");
    assert!(serde_json::from_str::<TerminalId>("\"t\\u0007\"").is_err());
    assert_eq!(
        TerminalId::new("x".repeat(MAX_TERMINAL_ID + 1)),
        Err(Error::InvalidTerminalId)
    );
}

#[test]
fn sheprd_terminal_ids_and_choices_roundtrip() {
    let sheprd_id = TerminalId::new("sheprd-0123456789abcdef0123456789abcdef").unwrap();
    assert!(sheprd_id.is_sheprd());
    assert!(!sheprd_id.is_tmux());
    assert_eq!(TerminalBackend::owner(&sheprd_id), TerminalBackend::Sheprd);

    let tmux_id = TerminalId::new("tmux-01234567-89ab-cdef-0123-456789abcdef").unwrap();
    assert!(tmux_id.is_tmux());
    assert!(!tmux_id.is_sheprd());
    assert_eq!(TerminalBackend::owner(&tmux_id), TerminalBackend::Tmux);

    let core_id = TerminalId::new("t7").unwrap();
    assert!(!core_id.is_sheprd());
    assert!(!core_id.is_tmux());
    assert_eq!(TerminalBackend::owner(&core_id), TerminalBackend::Core);

    // Invalid sheprd- prefixes are rejected by is_sheprd.
    assert!(!TerminalId::new("sheprd-").unwrap().is_sheprd());
    assert!(!TerminalId::new("sheprd-..").unwrap().is_sheprd());
    assert!(!TerminalId::new("sheprd-a/b").unwrap().is_sheprd());
    assert!(!TerminalId::new("sheprd-a b").unwrap().is_sheprd());

    // TerminalBackend parse/name/serde/available roundtrip.
    assert_eq!(
        TerminalBackend::parse("sheprd"),
        Some(TerminalBackend::Sheprd)
    );
    assert_eq!(TerminalBackend::Sheprd.name(), "sheprd");
    assert!(TerminalBackend::Sheprd.available(false));
    assert_eq!(
        TerminalBackend::selected(Some(TerminalBackend::Sheprd), false, false),
        TerminalBackend::Sheprd
    );
    let json = serde_json::to_string(&TerminalBackend::Sheprd).unwrap();
    assert_eq!(json, "\"sheprd\"");
    assert_eq!(
        serde_json::from_str::<TerminalBackend>(&json).unwrap(),
        TerminalBackend::Sheprd
    );

    // WorktreeBackend::SHEPRD parse/name/label/serde roundtrip.
    assert_eq!(
        WorktreeBackend::parse("sheprd"),
        Some(WorktreeBackend::SHEPRD)
    );
    assert_eq!(WorktreeBackend::SHEPRD.name(), "sheprd");
    assert_eq!(WorktreeBackend::SHEPRD.label(), "Sheprd");
    let wt_json = serde_json::to_string(&WorktreeBackend::SHEPRD).unwrap();
    assert_eq!(wt_json, "\"sheprd\"");
    assert_eq!(
        serde_json::from_str::<WorktreeBackend>(&wt_json).unwrap(),
        WorktreeBackend::SHEPRD
    );
}
