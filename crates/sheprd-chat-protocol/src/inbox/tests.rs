use super::*;

#[test]
fn paused_cancelled_and_expired_tickets_cannot_fire() -> io::Result<()> {
    let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
    release(&dir, 100, 1)?;
    let a = Ticket::arm(&dir, 101, 110)?;
    drop(Ticket::arm(&dir, 101, 110)?);
    assert_eq!(release(&dir, 109, 1)?.granted, 0);
    assert_eq!(release(&dir, 110, 0)?.granted, 0);
    assert!(Ticket::arm(&dir, 110, 120).is_err());
    assert!(!a.released(110));
    assert_eq!(release(&dir, 111, 1)?.granted, 1);
    assert!(a.released(111));
    assert_eq!(release(&dir, 111, 0)?.granted, 0);
    assert!(!a.released(111));
    assert_eq!(release(&dir, 112, 1)?.granted, 0);
    let b = Ticket::arm(&dir, 113, 120)?;
    assert_eq!(release(&dir, 121 + GRACE_MS, 1)?.granted, 0);
    assert!(!b.released(121 + GRACE_MS));
    drop((a, b));
    fs::remove_dir_all(dir)
}

#[test]
fn a_live_release_holds_the_only_slot_across_ticks_and_past_grace() -> io::Result<()> {
    let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
    release(&dir, 100, 1)?;
    let first = Ticket::arm(&dir, 100, 110)?;
    let second = Ticket::arm(&dir, 100, 111)?;
    assert_eq!(release(&dir, 111, 1)?.granted, 1);
    assert!(first.released(111));
    assert_eq!(release(&dir, 112, 1)?.granted, 0);
    assert!(!second.released(112));
    assert_eq!(release(&dir, 113, 0)?.held, 1);
    assert_eq!(release(&dir, 114, 1)?.held, 1);
    drop(first);
    assert_eq!(release(&dir, 115, 1)?.granted, 1);
    assert!(second.released(115));
    assert_eq!(release(&dir, 115 + GRACE_MS, 1)?.held, 1);
    drop(second);
    assert_eq!(release(&dir, 116 + GRACE_MS, 1)?.held, 0);
    fs::remove_dir_all(dir)
}

#[test]
fn a_crashed_owner_does_not_block_other_recoveries() -> io::Result<()> {
    let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
    release(&dir, 100, 1)?;
    let orphan = dir.join(format!("100-{}.ready", Uuid::new_v4()));
    fs::write(&orphan, [])?;
    let next = Ticket::arm(&dir, 100, 110)?;
    assert_eq!(release(&dir, 110, 1)?.granted, 1);
    assert!(next.released(110));
    assert!(!orphan.exists());
    drop(next);
    fs::remove_dir_all(dir)
}

#[test]
fn old_inboxes_do_not_advertise_push_controls() -> serde_json::Result<()> {
    let mut wire = serde_json::to_value(State::new())?;
    assert_eq!(wire["push_enabled"], true);
    if let Some(fields) = wire.as_object_mut() {
        fields.remove("push_enabled");
    }
    let old = State::deserialize(&wire)?;
    assert_eq!(old.push_enabled, None);
    assert_eq!(serde_json::to_value(old)?, wire);
    Ok(())
}
