use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::terminal_ux::prefix::{
    KeyOutcome, PrefixAction, PrefixKey, PrefixOutput, PrefixStateMachine,
};

#[test]
fn parses_prefix_specs_and_formats_labels() {
    assert_eq!(PrefixKey::default(), PrefixKey::CTRL_SPACE);
    assert_eq!(PrefixKey::CTRL_SPACE.raw_byte(), 0x00);
    assert_eq!(PrefixKey::CTRL_SPACE.label(), "Ctrl+Space");

    let ctrl_b = PrefixKey::parse("ctrl+b").unwrap();
    assert_eq!(ctrl_b.raw_byte(), 0x02);
    assert_eq!(ctrl_b.label(), "Ctrl+B");

    assert_eq!(PrefixKey::parse("C-b"), Some(ctrl_b));
    assert_eq!(PrefixKey::parse("^B"), Some(ctrl_b));
    assert_eq!(PrefixKey::parse("ctrl+space"), Some(PrefixKey::CTRL_SPACE));
    assert_eq!(PrefixKey::parse("ctrl+@"), Some(PrefixKey::CTRL_SPACE));
    assert_eq!(PrefixKey::parse("ctrl+]").unwrap().raw_byte(), 0x1d);
    assert_eq!(PrefixKey::parse("ctrl+\\").unwrap().raw_byte(), 0x1c);
    assert_eq!(PrefixKey::parse("invalid"), None);
    assert_eq!(PrefixKey::parse("alt+b"), None);
}

#[test]
fn raw_bytes_pass_through_untouched_including_ansi_and_kitty_sequences() {
    let mut sm = PrefixStateMachine::new(PrefixKey::CTRL_SPACE);
    let payload = b"echo \x1b[38;2;255;128;0mhi\x1b[0m\x1b_Ga=T,f=24;AAAA\x1b\\\x1b]52;c;aGk=\x07";
    assert_eq!(
        sm.feed_bytes(payload),
        vec![PrefixOutput::Forward(payload.to_vec())]
    );
    assert!(!sm.is_armed());
}

#[test]
fn double_prefix_sends_literal_prefix_byte() {
    let ctrl_b = PrefixKey::parse("ctrl+b").unwrap();
    let mut sm = PrefixStateMachine::new(ctrl_b);
    assert_eq!(
        sm.feed_bytes(&[0x02, 0x02]),
        vec![PrefixOutput::Forward(vec![0x02])]
    );
    assert!(!sm.is_armed());

    // Also works when split across two reads.
    assert!(sm.feed_bytes(&[0x02]).is_empty());
    assert!(sm.is_armed());
    assert_eq!(
        sm.feed_bytes(&[0x02, b'x']),
        vec![PrefixOutput::Forward(vec![0x02, b'x'])]
    );
    assert!(!sm.is_armed());
}

#[test]
fn all_raw_prefix_chords_dispatch_accurately() {
    let mut sm = PrefixStateMachine::new(PrefixKey::CTRL_SPACE);
    let cases = [
        (b'd', PrefixAction::Detach),
        (b's', PrefixAction::OpenSwitcher),
        (b'c', PrefixAction::NewSession),
        (b'n', PrefixAction::NextSession),
        (b'p', PrefixAction::PrevSession),
        (b'[', PrefixAction::ScrollbackMode),
        (b'f', PrefixAction::ClaimSize),
    ];
    for (chord, expected) in cases {
        let out = sm.feed_bytes(&[b'a', 0x00, chord, b'z']);
        assert_eq!(
            out,
            vec![
                PrefixOutput::Forward(vec![b'a']),
                PrefixOutput::Action(expected),
                PrefixOutput::Forward(vec![b'z']),
            ]
        );
        assert!(!sm.is_armed());
    }
}

#[test]
fn esc_and_unknown_chord_cancel_prefix_without_eating_next_bytes() {
    let mut sm = PrefixStateMachine::new(PrefixKey::CTRL_SPACE);
    assert_eq!(
        sm.feed_bytes(&[0x00, 0x1b, b'h', b'i']),
        vec![PrefixOutput::Forward(b"hi".to_vec())]
    );
    assert!(!sm.is_armed());

    assert_eq!(
        sm.feed_bytes(&[0x00, b'x', b'o', b'k']),
        vec![PrefixOutput::Forward(b"ok".to_vec())]
    );
    assert!(!sm.is_armed());
}

#[test]
fn key_event_prefix_state_machine_handles_chat_chords_and_double_prefix() {
    let ctrl_space = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL);
    let mut sm = PrefixStateMachine::new(PrefixKey::CTRL_SPACE);

    assert_eq!(sm.feed_key(ctrl_space), KeyOutcome::Consumed);
    assert!(sm.is_armed());
    assert_eq!(
        sm.feed_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
        KeyOutcome::Action(PrefixAction::OpenSwitcher)
    );
    assert!(!sm.is_armed());

    // Double prefix passes the literal key through to the inner view.
    assert_eq!(sm.feed_key(ctrl_space), KeyOutcome::Consumed);
    assert_eq!(sm.feed_key(ctrl_space), KeyOutcome::Forward(ctrl_space));

    // Release events never arm or consume prefix state.
    let mut release = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL);
    release.kind = KeyEventKind::Release;
    assert_eq!(sm.feed_key(release), KeyOutcome::Forward(release));
    assert!(!sm.is_armed());

    // Detach chord works with custom prefix key.
    let ctrl_b = KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL);
    let mut sm_b = PrefixStateMachine::new(PrefixKey::parse("ctrl+b").unwrap());
    assert_eq!(sm_b.feed_key(ctrl_b), KeyOutcome::Consumed);
    assert_eq!(
        sm_b.feed_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)),
        KeyOutcome::Action(PrefixAction::Detach)
    );
}

#[test]
fn kitty_keyboard_and_modify_other_keys_encoded_prefix_chords_work() {
    let mut sm = PrefixStateMachine::new(PrefixKey::CTRL_SPACE);

    // Kitty keyboard `ESC [ 32 ; 5 u` (Ctrl+Space) + raw 'd' -> Detach.
    assert_eq!(
        sm.feed_bytes(b"hi\x1b[32;5ud"),
        vec![
            PrefixOutput::Forward(b"hi".to_vec()),
            PrefixOutput::Action(PrefixAction::Detach),
        ]
    );
    assert!(!sm.is_armed());

    // Kitty event-type reporting: press + release of Ctrl+Space + Ctrl release
    // + encoded 's' press -> OpenSwitcher (releases must not disarm prefix!).
    assert!(
        sm.feed_bytes(b"\x1b[32;5:1u\x1b[32;5:3u\x1b[57442;1:3u")
            .is_empty()
    );
    assert!(sm.is_armed());
    assert_eq!(
        sm.feed_bytes(b"\x1b[115;1:1u"),
        vec![PrefixOutput::Action(PrefixAction::OpenSwitcher)]
    );
    assert!(!sm.is_armed());

    // Double-prefix in kitty mode forwards the exact encoded sequence.
    assert_eq!(
        sm.feed_bytes(b"\x1b[32;5u\x1b[32;5u"),
        vec![PrefixOutput::Forward(b"\x1b[32;5u".to_vec())]
    );
    assert!(!sm.is_armed());

    // Xterm `modifyOtherKeys` (`ESC [ 27 ; 5 ; 32 ~`) + '[' -> ScrollbackMode.
    assert_eq!(
        sm.feed_bytes(b"\x1b[27;5;32~["),
        vec![PrefixOutput::Action(PrefixAction::ScrollbackMode)]
    );

    // Custom `Ctrl+B` encoded across chunk splits (`\x1b[98;` + `5u` + `n`).
    let mut sm_b = PrefixStateMachine::new(PrefixKey::parse("ctrl+b").unwrap());
    assert!(sm_b.feed_bytes(b"\x1b[98;").is_empty());
    assert!(sm_b.feed_bytes(b"5u").is_empty());
    assert!(sm_b.is_armed());
    assert_eq!(
        sm_b.feed_bytes(b"n"),
        vec![PrefixOutput::Action(PrefixAction::NextSession)]
    );

    // Unrelated kitty-encoded keys, arrows, and bare Esc pass straight through.
    let mut sm_pass = PrefixStateMachine::new(PrefixKey::CTRL_SPACE);
    assert_eq!(
        sm_pass.feed_bytes(b"\x1b"),
        vec![PrefixOutput::Forward(b"\x1b".to_vec())]
    );
    assert_eq!(
        sm_pass.feed_bytes(b"\x1b[A\x1b[97;5u"),
        vec![PrefixOutput::Forward(b"\x1b[A\x1b[97;5u".to_vec())]
    );
}
