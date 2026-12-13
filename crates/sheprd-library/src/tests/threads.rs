use super::*;
use sheprd_chat_protocol::{
    Agent, Entry, EntryId, EntryKind, TurnEnd, TurnSummary,
    thread::{Record, Thread, ThreadId, file::Writer},
};

#[test]
fn every_kept_thread_is_imported_however_many() {
    let dir = tempfile::tempdir().unwrap();
    let threads = dir.path().join("threads");
    for number in 0..520_u64 {
        let id = ThreadId::random();
        let text = format!("See https://example.com/{number}");
        let entry = Entry {
            id: EntryId(1),
            kind: EntryKind::Agent { text },
        };
        let mut writer = Writer::open(&threads, &id).unwrap();
        writer.append(&[&entry]).unwrap();
        Record {
            created_ms: 1,
            cwd: dir.path().to_owned(),
            thread: Thread::new(id, Agent::Claude),
            title: String::new(),
            // Several in each moment.
            updated_ms: 1 + number / 4,
        }
        .write(&threads)
        .unwrap();
    }
    let mut library = open(dir.path());
    let added =
        import::threads(&mut library, &host("a"), &threads, None, |_| None, |_| true).unwrap();
    assert_eq!(added, 520);
}

#[test]
fn an_import_cut_short_goes_on_where_it_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let threads = dir.path().join("threads");
    for number in 1..=3 {
        let id = ThreadId::random();
        let text = format!("See https://example.com/{number}");
        let entry = Entry {
            id: EntryId(1),
            kind: EntryKind::Agent { text },
        };
        Writer::open(&threads, &id)
            .unwrap()
            .append(&[&entry])
            .unwrap();
        Record {
            created_ms: number * 1_000,
            cwd: dir.path().to_owned(),
            thread: Thread::new(id, Agent::Claude),
            title: String::new(),
            updated_ms: number * 1_000,
        }
        .write(&threads)
        .unwrap();
    }
    let mut library = open(dir.path());
    let run = |library: &mut Library, limit| {
        import::threads(library, &host("a"), &threads, limit, |_| None, |_| true).unwrap()
    };
    // Out of time at once: nothing is imported, and nothing is called done.
    assert_eq!(run(&mut library, Some(std::time::Duration::ZERO)), 0);
    // As if the process ended after the newest thread.
    library.imported(Some(3_000)).unwrap();
    assert_eq!(run(&mut library, None), 2);
    assert_eq!(
        labels(&library, &Filter::default()),
        ["https://example.com/2", "https://example.com/1"]
    );
    assert_eq!(run(&mut library, None), 0);
}

#[test]
fn kept_threads_are_imported_once_at_the_end_of_their_turns() {
    let dir = tempfile::tempdir().unwrap();
    let threads = dir.path().join("threads");
    let id = ThreadId::random();
    let entry = |number, kind| Entry {
        id: EntryId(number),
        kind,
    };
    let agent = |text: &str| EntryKind::Agent { text: text.into() };
    let turn = |ended_ms| {
        EntryKind::Turn(TurnSummary {
            patch: None,
            duration_ms: 1,
            ended_ms,
            end: TurnEnd::Done,
            tokens: None,
        })
    };
    let entries = [
        entry(1, agent("See https://example.com/one")),
        entry(2, turn(Some(5_000))),
        entry(3, agent("See https://example.com/two")),
        entry(4, turn(Some(9_000))),
        entry(
            5,
            agent("See https://example.com/three and https://secret.example/"),
        ),
    ];
    let mut writer = Writer::open(&threads, &id).unwrap();
    writer.append(&entries.iter().collect::<Vec<_>>()).unwrap();
    Record {
        created_ms: 1_000,
        cwd: dir.path().to_owned(),
        thread: Thread::new(id, Agent::Claude),
        title: "Where are the links".into(),
        updated_ms: 9_000,
    }
    .write(&threads)
    .unwrap();
    std::fs::write(threads.join("broken.json"), b"{").unwrap();

    let mut library = open(dir.path());
    let mut run = || {
        import::threads(
            &mut library,
            &host("a"),
            &threads,
            None,
            |_| Some("sheprd".into()),
            |url| !url.contains("secret"),
        )
        .unwrap()
    };
    assert_eq!((run(), run()), (3, 0));
    let items = library.list(&Filter::default(), 10).unwrap();
    let times: Vec<_> = items.iter().map(|item| item.at).collect();
    assert_eq!(times, [9_000, 9_000, 5_000]);
    assert_eq!(items[0].source.chat, "Where are the links");
    assert_eq!(items[0].source.agent, "claude");
    assert_eq!(items[0].source.session, id.to_string());
}
