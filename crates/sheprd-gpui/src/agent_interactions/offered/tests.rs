use super::*;
use crate::agent_interactions::{EscalationLevel, SourceKey, UpsertInteraction, parse};
use std::time::Instant;

fn ask(store: &mut InteractionStore) -> String {
    let id = store.upsert(UpsertInteraction {
        source: SourceKey {
            window_id: None,
            pane_id: Some("p1".into()),
        },
        agent_label: "Agent".into(),
        workspace_label: "Work".into(),
        workspace_root: None,
        entry_id: None,
        source_revision: None,
        directive_index: None,
        parsed: parse::parse_block(
            parse::BlockDirective::Secret,
            "Provide the key",
            "key: API_KEY\ndest: env-file:.env.local",
        ),
        display_level: EscalationLevel::WindowModal,
        manual_open: true,
        now: Instant::now(),
        volume: 0,
    });
    store.offer_secret(&id, EndpointId::random());
    id
}

fn card<'a>(store: &'a InteractionStore, id: &str) -> &'a ActiveInteraction {
    store.items.iter().find(|item| item.id == id).unwrap()
}

#[test]
fn a_card_a_phone_answered_takes_no_other_answer() {
    let mut store = InteractionStore::default();
    let id = ask(&mut store);
    let request = store.offered_secrets().remove(0);
    assert!(store.answered_by_phone(&request.id, "Injected API_KEY".into()));
    assert_eq!(store.offered_secrets(), []);
    assert!(!card(&store, &id).takes_secret());
    assert_eq!(store.withdraw(&id), Withdrawn::Busy);
    assert_eq!(
        card(&store, &id).feedback.as_deref(),
        Some("Injected API_KEY")
    );
}

#[test]
fn a_card_being_written_takes_no_second_click() {
    let mut store = InteractionStore::default();
    let id = ask(&mut store);
    let Withdrawn::Take(request) = store.withdraw(&id) else {
        panic!("not offered");
    };
    assert_eq!(store.offered_secrets(), []);
    assert_eq!(store.withdraw(&id), Withdrawn::Busy);
    // A phone's answer heard meanwhile still closes it.
    assert!(store.answered_by_phone(&request.id, "Injected API_KEY".into()));
    store.settle(&id, None);
    assert_eq!(card(&store, &id).offered, Some(Offered::Answered));
}

#[test]
fn a_card_offered_again_reaches_phones_and_a_written_one_does_not() {
    let mut store = InteractionStore::default();
    let id = ask(&mut store);
    let Withdrawn::Take(request) = store.withdraw(&id) else {
        panic!("not offered");
    };
    store.settle(&id, Some(Offered::Open(request.clone())));
    assert_eq!(store.offered_secrets(), [request]);
    assert!(card(&store, &id).takes_secret());

    assert!(matches!(store.withdraw(&id), Withdrawn::Take(_)));
    store.settle(&id, None);
    assert_eq!(store.offered_secrets(), []);
    // Written here, it is the desktop's alone, as a card never offered is.
    assert_eq!(store.withdraw(&id), Withdrawn::Local);
}
