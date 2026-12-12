use super::*;
use sheprd_chat_protocol::{DeliveryTarget, Device, Origin, Via};

fn delivery(harness: &Harness) -> Command {
    let chat = harness.transcript();
    Command::DeliverPrompt {
        draft_editor: None,
        target: Box::new(DeliveryTarget {
            epoch: harness.session.cursor().epoch,
            agent: chat.agent.clone(),
            model: chat
                .current_choice(sheprd_chat_protocol::OptionCategory::Model)
                .map(str::to_owned),
            auto_accept: chat.auto_accept,
            seq: None,
        }),
        text: "same".to_owned(),
        attachments: vec![],
        origin: Origin::new(Device::PhoneApp, Via::Lan),
    }
}

#[test]
fn guarded_delivery_rechecks_destination_before_queueing() {
    let mut h = ready();
    prompt(&mut h, 0, "working");
    for field in 0..6 {
        let mut command = delivery(&h);
        let Command::DeliverPrompt { target, text, .. } = &mut command else {
            unreachable!()
        };
        match field {
            0 => target.agent.push('!'),
            1 => target.model = Some("changed".into()),
            2 => target.epoch = Uuid::new_v4(),
            3 => target.auto_accept = !target.auto_accept,
            4 => target.seq = Some(h.session.cursor().seq),
            _ => *text = " /reset".to_owned(),
        }
        h.command(0, command);
        assert!(h.transcript().queued.is_empty());
    }
    let command = delivery(&h);
    let id = h.command(0, command.clone());
    h.input(Input::Command {
        conn: ConnId(0),
        id,
        command: command.clone(),
    });
    assert_eq!(h.transcript().queued.len(), 1);
    assert_eq!(h.transcript().queued[0].id, id);
    h.command(0, command);
    assert_eq!(h.transcript().queued.len(), 2);
    assert!(h.transcript().queued.iter().all(|row| !row.steered));
}

#[test]
fn automatic_delivery_requires_the_original_cursor() {
    let mut h = ready();
    for stale in [true, false] {
        let mut command = delivery(&h);
        let Command::DeliverPrompt { target, .. } = &mut command else {
            unreachable!()
        };
        target.seq = Some(h.session.cursor().seq + u64::from(stale));
        h.command(0, command);
        assert_eq!(matches!(h.transcript().status, Status::Idle), stale);
    }
}

#[test]
fn only_the_submitted_draft_is_retired() {
    let mut h = ready();
    prompt(&mut h, 0, "working");
    let editor = sheprd_chat_protocol::EditorId::random();
    for (source, words, expected) in [
        (sheprd_chat_protocol::EditorId::random(), "same", "same"),
        (editor, "newer", "newer"),
        (editor, "same", ""),
    ] {
        h.command(
            0,
            Command::SetDraft {
                editor: source,
                text: words.to_owned(),
            },
        );
        let mut command = delivery(&h);
        let Command::DeliverPrompt { draft_editor, .. } = &mut command else {
            unreachable!()
        };
        *draft_editor = Some(editor);
        h.command(0, command);
        assert_eq!(h.transcript().draft.as_ref().unwrap().text, expected);
    }
}
