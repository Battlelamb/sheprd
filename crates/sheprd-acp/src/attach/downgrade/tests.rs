#![allow(clippy::unwrap_used, clippy::expect_used)]

use sheprd_chat_protocol::{
    Activity, ActivityKind, ActivityState, Cursor, PermissionId, Status, Transcript,
};

use super::*;

fn activity() -> Change {
    Change::Activity {
        activity: Activity {
            call_id: "task".to_owned(),
            detail: None,
            finished_ms: None,
            kind: ActivityKind::Subagent,
            label: "Review the reducer tests".to_owned(),
            started_ms: 1_000,
            state: ActivityState::Running,
            stoppable: false,
        },
    }
}

fn change(change: Change, seq: u64, epoch: Cursor) -> ServerMessage {
    ServerMessage::Change {
        change,
        cursor: Cursor { seq, ..epoch },
    }
}

fn snapshot(clients: u32, cursor: Cursor) -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.clients = clients;
    ServerMessage::Snapshot {
        cursor,
        transcript: Box::new(transcript),
    }
}

#[test]
fn a_current_client_gets_every_message_unchanged() {
    let mut downgrade = Downgrade::new(REVISION, false, false, false);
    let epoch = Cursor::new_epoch();
    let message = change(activity(), 1, epoch);
    assert_eq!(downgrade.message(message.clone()), Some(message));
}

#[test]
fn an_older_client_gets_the_client_count_it_holds_at_the_same_cursor() {
    let mut downgrade = Downgrade::new(0, false, false, false);
    let epoch = Cursor::new_epoch();
    assert!(downgrade.message(snapshot(2, epoch)).is_some());
    assert_eq!(
        downgrade.message(change(activity(), 1, epoch)),
        Some(change(Change::Clients { count: 2 }, 1, epoch))
    );
    let count = change(Change::Clients { count: 3 }, 2, epoch);
    assert_eq!(downgrade.message(count.clone()), Some(count));
    assert_eq!(
        downgrade.message(change(activity(), 3, epoch)),
        Some(change(Change::Clients { count: 3 }, 3, epoch)),
        "the count follows the changes the client applied"
    );
}

#[test]
fn an_older_client_gets_changes_it_knows_unchanged() {
    let mut downgrade = Downgrade::new(0, false, false, false);
    let epoch = Cursor::new_epoch();
    downgrade.message(snapshot(1, epoch));
    for known in [
        Change::Status {
            status: Status::Working,
        },
        Change::PermissionResolved {
            id: PermissionId(4),
        },
    ] {
        let message = change(known, 1, epoch);
        assert_eq!(downgrade.message(message.clone()), Some(message));
    }
}

#[test]
fn an_older_client_without_a_snapshot_is_dropped_rather_than_guessed_at() {
    let mut downgrade = Downgrade::new(0, false, false, false);
    let epoch = Cursor::new_epoch();
    assert_eq!(downgrade.message(change(activity(), 1, epoch)), None);
}

#[test]
fn a_client_before_harnesses_gets_the_count_in_their_place() {
    let harnesses = Change::Harnesses { harnesses: None };
    let epoch = Cursor::new_epoch();
    let mut revision_one = Downgrade::new(1, false, false, false);
    assert!(revision_one.message(snapshot(1, epoch)).is_some());
    // Revision 1 reads activities but not the choice of agents.
    let activity = change(activity(), 1, epoch);
    assert_eq!(revision_one.message(activity.clone()), Some(activity));
    assert_eq!(
        revision_one.message(change(harnesses.clone(), 2, epoch)),
        Some(change(Change::Clients { count: 1 }, 2, epoch))
    );
    let mut current = Downgrade::new(REVISION, false, false, false);
    let message = change(harnesses, 1, epoch);
    assert_eq!(current.message(message.clone()), Some(message));
}

#[test]
fn a_client_before_pull_requests_gets_the_count_in_their_place() {
    let pull = Change::PullRequest {
        pull_request: PullRequest::parse("https://github.com/o/r/pull/1").unwrap(),
    };
    let epoch = Cursor::new_epoch();
    let mut revision_two = Downgrade::new(2, false, false, false);
    assert!(revision_two.message(snapshot(1, epoch)).is_some());
    let harnesses = change(Change::Harnesses { harnesses: None }, 1, epoch);
    assert_eq!(revision_two.message(harnesses.clone()), Some(harnesses));
    assert_eq!(
        revision_two.message(change(pull.clone(), 2, epoch)),
        Some(change(Change::Clients { count: 1 }, 2, epoch))
    );
    let mut current = Downgrade::new(REVISION, false, false, false);
    let message = change(pull, 1, epoch);
    assert_eq!(current.message(message.clone()), Some(message));
}

mod briefs;
mod delta;
mod live_buttons;

fn handoff_entry() -> Entry {
    Entry {
        id: sheprd_chat_protocol::EntryId(4),
        kind: EntryKind::Handoff(sheprd_chat_protocol::HandedOver {
            from: Some(sheprd_chat_protocol::Agent::Claude),
            kept: 3,
            omitted: 0,
            resumed: false,
            to: sheprd_chat_protocol::Agent::Codex,
        }),
    }
}

#[test]
fn a_client_before_threads_gets_handoffs_as_notices_and_no_thread() {
    use sheprd_chat_protocol::{
        Agent,
        thread::{Thread, ThreadId},
    };
    let mut downgrade = Downgrade::new(4, false, false, false);
    let epoch = Cursor::new_epoch();
    let thread = Thread::new(ThreadId::random(), Agent::Claude);
    let mut transcript = Transcript::new("Codex");
    transcript.clients = 1;
    transcript.entries.push(handoff_entry());
    transcript.thread = Some(thread.clone());
    let Some(ServerMessage::Snapshot { transcript, .. }) =
        downgrade.message(ServerMessage::Snapshot {
            cursor: epoch,
            transcript: Box::new(transcript),
        })
    else {
        panic!("no snapshot");
    };
    assert_eq!(transcript.thread, None);
    let EntryKind::Notice { text, .. } = &transcript.entries[0].kind else {
        panic!("not a notice");
    };
    assert!(text.starts_with("Codex continues this conversation"));

    let Some(ServerMessage::Change {
        change: Change::Push { entry },
        ..
    }) = downgrade.message(change(
        Change::Push {
            entry: handoff_entry(),
        },
        1,
        epoch,
    ))
    else {
        panic!("no push");
    };
    assert!(matches!(entry.kind, EntryKind::Notice { .. }));
    assert_eq!(
        downgrade.message(change(Change::Thread { thread }, 2, epoch)),
        Some(change(Change::Clients { count: 1 }, 2, epoch))
    );
}

#[test]
fn a_client_of_threads_gets_handoffs_as_they_are() {
    let mut downgrade = Downgrade::new(REVISION, false, false, false);
    let epoch = Cursor::new_epoch();
    let push = change(
        Change::Push {
            entry: handoff_entry(),
        },
        1,
        epoch,
    );
    assert_eq!(downgrade.message(push.clone()), Some(push));
}

#[test]
fn an_older_client_reads_a_guests_words_named_in_their_text() {
    let guest = sheprd_chat_protocol::Guest::new("Bob", "tma");
    let entry = Entry {
        id: sheprd_chat_protocol::EntryId(4),
        kind: EntryKind::User {
            guest: Some(guest.clone()),
            text: "hi".to_owned(),
            files: 0,
            note: None,
        },
    };
    let mut transcript = Transcript::new("Claude");
    transcript.entries.push(entry.clone());
    let epoch = Cursor::new_epoch();
    let mut downgrade = Downgrade::new(5, false, false, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) =
        downgrade.message(ServerMessage::Snapshot {
            cursor: epoch,
            transcript: Box::new(transcript),
        })
    else {
        panic!("no snapshot");
    };
    let named = EntryKind::User {
        guest: None,
        text: "Bob via tma: hi".to_owned(),
        files: 0,
        note: None,
    };
    assert_eq!(transcript.entries[0].kind, named);
    let Some(ServerMessage::Change {
        change: Change::Push { entry: pushed },
        ..
    }) = downgrade.message(change(
        Change::Push {
            entry: entry.clone(),
        },
        1,
        epoch,
    ))
    else {
        panic!("no push");
    };
    assert_eq!(pushed.kind, named);
    // A current client gets the guest as it is.
    let mut current = Downgrade::new(REVISION, false, false, false);
    let push = change(Change::Push { entry }, 1, epoch);
    assert_eq!(current.message(push.clone()), Some(push));
}

#[test]
fn drafts_reach_only_the_clients_that_read_them() {
    let draft = Change::Draft {
        draft: sheprd_chat_protocol::Draft {
            text: "half".to_owned(),
            editor: sheprd_chat_protocol::EditorId::random(),
        },
    };
    let epoch = Cursor::new_epoch();
    let with_draft = |clients| {
        let mut transcript = Transcript::new("Claude");
        transcript.clients = clients;
        transcript.draft = Some(sheprd_chat_protocol::Draft::default());
        ServerMessage::Snapshot {
            cursor: epoch,
            transcript: Box::new(transcript),
        }
    };
    let mut guests = Downgrade::new(6, false, false, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) = guests.message(with_draft(2)) else {
        panic!("no snapshot");
    };
    assert_eq!(transcript.draft, None);
    assert_eq!(
        guests.message(change(draft.clone(), 1, epoch)),
        Some(change(Change::Clients { count: 2 }, 1, epoch))
    );
    // The remote control daemon reads revision 4 and asks for drafts.
    let mut daemon = Downgrade::new(4, true, false, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) = daemon.message(with_draft(2)) else {
        panic!("no snapshot");
    };
    assert!(transcript.draft.is_some());
    let message = change(draft, 1, epoch);
    assert_eq!(daemon.message(message.clone()), Some(message));
}

#[test]
fn history_pages_reach_only_clients_at_revision_eight_or_later() {
    let page = ServerMessage::History {
        id: sheprd_chat_protocol::CommandId::random(),
        entries: vec![Entry {
            id: sheprd_chat_protocol::EntryId(1),
            kind: EntryKind::User {
                guest: None,
                text: "earlier".to_owned(),
                files: 0,
                note: None,
            },
        }],
        has_more: false,
        trimmed: false,
    };
    let mut older = Downgrade::new(7, false, false, false);
    assert_eq!(older.message(page.clone()), None);
    let mut current = Downgrade::new(REVISION, false, false, false);
    assert_eq!(current.message(page.clone()), Some(page));
}

#[test]
fn auth_reaches_only_clients_that_opt_in_or_meet_revision() {
    let epoch = Cursor::new_epoch();
    let prompt = sheprd_chat_protocol::AuthPrompt {
        agent: "codex".to_owned(),
        agent_name: "Codex".to_owned(),
        methods: Vec::new(),
        state: sheprd_chat_protocol::AuthState::Required {
            message: "Sign in required".to_owned(),
        },
    };
    let auth_change = Change::Auth {
        auth: Some(prompt.clone()),
    };
    let with_auth = |clients| {
        let mut transcript = Transcript::new("Codex");
        transcript.clients = clients;
        transcript.auth = Some(prompt.clone());
        ServerMessage::Snapshot {
            cursor: epoch,
            transcript: Box::new(transcript),
        }
    };

    // An older remote-control daemon (rev 4 + drafts=true, auth=false) must NOT receive Change::Auth.
    let mut older_daemon = Downgrade::new(4, true, false, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) = older_daemon.message(with_auth(2))
    else {
        panic!("no snapshot");
    };
    assert_eq!(transcript.auth, None);
    assert_eq!(
        older_daemon.message(change(auth_change.clone(), 1, epoch)),
        Some(change(Change::Clients { count: 2 }, 1, epoch))
    );

    // An older desktop client (rev 8, drafts=true, auth=false) must NOT receive Change::Auth either.
    let mut older_desktop = Downgrade::new(8, false, false, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) = older_desktop.message(with_auth(2))
    else {
        panic!("no snapshot");
    };
    assert_eq!(transcript.auth, None);
    assert_eq!(
        older_desktop.message(change(auth_change.clone(), 1, epoch)),
        Some(change(Change::Clients { count: 2 }, 1, epoch))
    );

    // An updated remote-control daemon (rev 4 + drafts=true + auth=true) receives both snapshot & change.
    let mut updated_daemon = Downgrade::new(4, true, true, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) = updated_daemon.message(with_auth(2))
    else {
        panic!("no snapshot");
    };
    assert!(transcript.auth.is_some());
    let message = change(auth_change.clone(), 1, epoch);
    assert_eq!(updated_daemon.message(message.clone()), Some(message));

    // A revision 9 client receives auth automatically without setting the flag.
    let mut current = Downgrade::new(REVISION, false, false, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) = current.message(with_auth(2)) else {
        panic!("no snapshot");
    };
    assert!(transcript.auth.is_some());
    let message = change(auth_change, 1, epoch);
    assert_eq!(current.message(message.clone()), Some(message));
}

#[test]
fn an_outline_goes_only_to_a_client_that_reads_it() {
    let outline = || ServerMessage::Outline {
        id: sheprd_chat_protocol::CommandId::random(),
        turns: Vec::new(),
        gap: None,
    };
    assert_eq!(
        Downgrade::new(12, true, true, true).message(outline()),
        None
    );
    assert!(
        Downgrade::new(13, false, false, false)
            .message(outline())
            .is_some()
    );
}

#[test]
fn a_client_before_viewed_never_learns_of_pull_requests_only_read() {
    use sheprd_chat_protocol::PullRequestAction::{Merged, Viewed};
    let pull = |number, actions: &[_]| PullRequest::new("o/r", number, actions.to_vec()).unwrap();
    let epoch = Cursor::new_epoch();
    let mut transcript = Transcript::new("Claude");
    transcript.clients = 1;
    transcript.pull_requests = vec![pull(1, &[Viewed]), pull(2, &[Viewed, Merged]), pull(3, &[])];
    let snapshot = ServerMessage::Snapshot {
        cursor: epoch,
        transcript: Box::new(transcript),
    };
    let listed = |value: Change| change(value, 1, epoch);
    let mut older = Downgrade::new(11, false, false, false);
    let Some(ServerMessage::Snapshot { transcript, .. }) = older.message(snapshot.clone()) else {
        panic!("expected a snapshot");
    };
    assert_eq!(transcript.pull_requests, [pull(2, &[Merged]), pull(3, &[])]);
    let read = listed(Change::PullRequest {
        pull_request: pull(4, &[Viewed]),
    });
    assert_eq!(
        older.message(read.clone()),
        Some(listed(Change::Clients { count: 1 }))
    );
    let merged = listed(Change::PullRequest {
        pull_request: pull(1, &[Merged]),
    });
    assert_eq!(older.message(merged.clone()), Some(merged));
    // The phones' daemon asks for them, though it reads revision 4.
    for mut asking in [
        Downgrade::new(4, true, true, true),
        Downgrade::new(REVISION, false, false, false),
    ] {
        let Some(ServerMessage::Snapshot { transcript, .. }) = asking.message(snapshot.clone())
        else {
            panic!("expected a snapshot");
        };
        assert_eq!(transcript.pull_requests.len(), 3);
        assert_eq!(asking.message(read.clone()), Some(read.clone()));
    }
}

#[test]
fn inbox_goes_only_to_capable_clients() {
    let epoch = Cursor::new_epoch();
    let event = change(
        Change::Inbox {
            state: sheprd_chat_protocol::inbox::State::new(),
        },
        1,
        epoch,
    );
    for (revision, opt_in) in [(4, false), (4, true), (17, false), (18, false)] {
        let mut client = Downgrade::new(revision, false, false, false);
        client.inbox = opt_in;
        client.message(snapshot(3, epoch));
        let expected = if opt_in || revision >= 18 {
            event.clone()
        } else {
            change(Change::Clients { count: 3 }, 1, epoch)
        };
        assert_eq!(client.message(event.clone()), Some(expected));
    }
}
