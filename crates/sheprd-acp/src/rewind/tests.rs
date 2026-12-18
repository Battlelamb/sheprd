use super::*;
use sheprd_chat_protocol::{
    Agent, Entry,
    thread::{Thread, file::Writer},
};
use std::fs;

fn prompt(id: u64, text: &str, files: usize) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::User {
            text: text.into(),
            files,
            guest: None,
            note: Some("hidden notes".into()),
        },
    }
}

#[test]
fn rewind_preview_requires_exact_arguments() {
    let id = ThreadId::random();
    let text = id.to_string();
    let parse = |args: &[&str]| crate::cli::parse(args.iter().map(OsString::from));
    assert_eq!(
        parse(&["rewind", &text, "42"]),
        Ok(Parsed::Rewind(Command {
            thread: id,
            prompt: EntryId(42),
            files: false,
            apply: false,
        }))
    );
    assert!(parse(&["rewind", &text, "42", "--files", "--apply"]).is_ok());
    assert!(parse(&["rewind", &text, "42", "--yes"]).is_err());
    assert!(parse(&["rewind", &text, "-1"]).is_err());
    assert!(parse(&["rewind", "bad", "1"]).is_err());
}

#[test]
fn only_visible_earlier_messages_reach_a_fresh_launch() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let id = ThreadId::random();
    let record = Record {
        thread: Thread::new(id, Agent::Codex),
        created_ms: 1,
        updated_ms: 2,
        cwd: dir.into(),
        title: "sample".into(),
    };
    record.write(dir)?;
    let mut writer = Writer::open(dir, &id)?;
    writer.append(&[
        &prompt(1, "first\n/private/attachment", 1),
        &Entry {
            id: EntryId(2),
            kind: EntryKind::Thought {
                text: "private thoughts".into(),
            },
        },
        &Entry {
            id: EntryId(3),
            kind: EntryKind::Agent {
                text: "reply".into(),
            },
        },
        &prompt(4, "excluded", 0),
        &prompt(5, "later", 0),
    ])?;
    let original = fs::read(writer.path())?;
    let mut command = Command {
        thread: id,
        prompt: EntryId(4),
        files: false,
        apply: true,
    };
    let (lock, launch) = source(dir, dir, &command)?;
    assert!(source(dir, dir, &command).is_err());
    assert!(launch.fork.is_none());
    let child = ThreadId::random();
    launch.write(dir, child)?;
    let start = Launch::take(dir, child)?;
    assert!(Launch::take(dir, child).is_err());
    assert_eq!(
        start.parent,
        Some(Parent {
            thread: id,
            through: EntryId(3)
        })
    );
    assert!(start.quote.contains("first") && start.quote.contains("reply"));
    for absent in ["private", "excluded", "later", "hidden notes"] {
        assert!(!start.quote.contains(absent));
    }
    drop(lock);
    command.prompt = EntryId(3);
    assert!(source(dir, dir, &command).is_err());
    command.prompt = EntryId(1);
    assert!(source(dir, dir, &command)?.1.parent.is_none());
    assert_eq!(original, fs::read(writer.path())?);
    fs::write(dir.join(format!("{id}.turns")), b"corrupt")?;
    assert!(source(dir, dir, &command).is_err());
    Ok(())
}

#[test]
fn concurrent_kept_chat_blocks_file_rewind_only_in_its_checkout() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let checkout = dir.join("checkout");
    let id = ThreadId::random();
    let peer = ThreadId::random();
    Record {
        thread: Thread::new(peer, Agent::Claude),
        created_ms: 1,
        updated_ms: 2,
        cwd: checkout.join("nested"),
        title: "another writer".into(),
    }
    .write(dir)?;
    let live = thread::Lock::acquire(dir, &peer)?;
    assert!(other_threads(dir, &checkout, id).is_err());
    assert!(other_threads(dir, &dir.join("elsewhere"), id)?.is_empty());
    drop(live);
    let held = other_threads(dir, &checkout, id)?;
    assert!(thread::Lock::acquire(dir, &peer).is_err());
    drop(held);
    assert!(thread::Lock::acquire(dir, &peer).is_ok());
    Ok(())
}
