//! Agents' files can hold NUL, which every peer's validation refuses; one
//! such record used to stop a host's replication for good.
use super::*;

fn texts(store: &Store) -> Vec<String> {
    let session = &store.sessions(None, 1).unwrap()[0];
    let mut texts: Vec<_> = store
        .events(&session.id, 0, 10)
        .unwrap()
        .into_iter()
        .map(|event| event.text)
        .collect();
    texts.extend(session.title.clone());
    texts
}

#[test]
fn text_with_nul_is_indexed_and_replicated_without_it() {
    let (mut a, mut b) = (Store::in_memory().unwrap(), Store::in_memory().unwrap());
    let (dir, host, root) = source(&mut a, "A", 1);
    fs::write(
        dir.path().join("session.jsonl"),
        "{\"type\":\"user\",\"message\":{\"content\":\"sent\\u0000\\u0000done\"}}\n",
    )
    .unwrap();
    index(&mut a, &host, &[root], &Redactor::new(None), NOW).unwrap();
    converge(&mut a, &mut b, "B");
    for store in [&a, &b] {
        assert_eq!(
            store
                .events(&store.sessions(None, 1).unwrap()[0].id, 0, 10)
                .unwrap()[0]
                .text,
            "sentdone"
        );
    }
}

/// Rewrites `store`'s first journal record as an older build left it.
fn as_older_build(store: &Store, edit: impl FnOnce(&mut Record)) {
    let (position, payload): (i64, String) = store
        .connection
        .query_row(
            "SELECT position, payload FROM trace_journal ORDER BY position LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let mut record: Record = serde_json::from_str(&payload).unwrap();
    edit(&mut record);
    store
        .connection
        .execute(
            "UPDATE trace_journal SET payload = ?1 WHERE position = ?2",
            rusqlite::params![serde_json::to_string(&record).unwrap(), position],
        )
        .unwrap();
}

fn journal(store: &Store) -> Vec<String> {
    let mut query = store
        .connection
        .prepare("SELECT payload FROM trace_journal ORDER BY origin, sequence")
        .unwrap();
    query
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn journals_holding_nul_from_older_builds_replicate_and_echo_back() {
    let (mut a, mut b) = (Store::in_memory().unwrap(), Store::in_memory().unwrap());
    let _a = source(&mut a, "A", 2);
    as_older_build(&a, |record| {
        record.events[0].text.push_str("\0\0");
        record.session.title = Some("ti\0tle".into());
        record.session.native_id.push('\0');
    });
    converge(&mut a, &mut b, "B");
    assert!(texts(&b).iter().all(|text| !text.contains('\0')));
    assert!(texts(&b).contains(&"title".to_owned()));
    assert!(
        b.sessions(None, 10)
            .unwrap()
            .iter()
            .all(|session| !session.native_id.contains('\0'))
    );
    // B forwards A's own record back; it must match the one A holds.
    converge(&mut b, &mut a, "A");
    assert_eq!(log_len(&a), log_len(&b));
}

/// Peers have always accepted NUL in usage models, so a record holding one
/// travels unchanged: an older host still recognises its own record when an
/// upgraded one forwards it, and every copy along the way is the same.
#[test]
fn usage_model_with_nul_from_an_older_peer_stays_as_accepted() {
    let [mut old, mut a, mut b] = [(); 3].map(|()| Store::in_memory().unwrap());
    let _old = source(&mut old, "Old", 1);
    as_older_build(&old, |record| {
        record.usage.push(crate::usage::Usage {
            seq: 0,
            at: 1,
            model: "mo\0del".into(),
            speed: Default::default(),
            tokens: Default::default(),
        });
    });
    converge(&mut old, &mut a, "A");
    converge(&mut a, &mut b, "B");
    // The upgraded hosts forward it back to its origin and to each other.
    converge(&mut b, &mut old, "Old");
    converge(&mut b, &mut a, "A");
    assert_eq!(journal(&a), journal(&old));
    assert_eq!(journal(&b), journal(&old));
    assert!(journal(&b)[0].contains("mo\\u0000del"));
}
