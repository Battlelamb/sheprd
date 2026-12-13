use super::*;
use sheprd_chat_protocol::inbox::Ticket;

#[test]
fn inbox_and_ordinary_starts_share_the_last_slot_even_across_restart() {
    let fixture = Fixture::new();
    let mut settings = fixture.settings();
    settings.caps.max_agents = 1;
    let store = fixture.store();
    let plan = capped_plan();
    let slots = Arc::new(Slots::default());
    let dir = fixture.root().join("chat-recovery");
    let tick =
        |slots: &Slots, now, paused| slots.recover(&store, &settings, &dir, now, paused).unwrap();
    let start = |slots: &Arc<Slots>| agent_cap(&store, &settings, slots, &plan, "a", 0);
    assert_eq!(tick(&slots, 100, false), 0);
    let first = Ticket::arm(&dir, 100, 110).unwrap();
    let second = Ticket::arm(&dir, 100, 111).unwrap();
    let regular = start(&slots).unwrap();
    assert_eq!(tick(&slots, 111, false), 0);
    assert!(!first.released(111));
    drop(regular);
    assert_eq!(tick(&slots, 112, false), 1);
    assert!(first.released(112));
    assert_eq!(tick(&slots, 113, false), 0);
    assert!(!second.released(113));
    assert!(matches!(start(&slots), Err(Halt::HostAgents)));
    assert_eq!(room(&store, &settings, &slots, &plan, "a"), 0);
    let restarted = Arc::new(Slots::default());
    assert_eq!(tick(&restarted, 114, true), 0);
    assert!(matches!(start(&restarted), Err(Halt::HostAgents)));
    assert_eq!(tick(&restarted, 115, false), 0);
    assert!(first.released(115));
    drop(first);
    assert_eq!(tick(&restarted, 116, false), 1);
    assert!(second.released(116));
    drop(second);
    assert_eq!(tick(&restarted, 117, false), 0);
    drop(start(&restarted).unwrap());
}
