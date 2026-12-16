use super::*;

#[test]
fn codex_title_uses_the_composer_text_or_the_attachment_name_alone() {
    use sheprd_chat_protocol::{Attachment, Device, Origin, Via};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.md");
    std::fs::write(&path, "private notes").unwrap();
    for (text, title) in [
        ("Update\n Android settings", "Update Android settings"),
        ("", "📎 settings.md"),
    ] {
        let mut harness = ready();
        harness.session.config.harness = Some(Agent::Codex);
        harness.command(
            0,
            Command::Prompt {
                origin: Some(Origin::new(Device::Desktop, Via::Local)),
                text: text.to_owned(),
                attachments: vec![Attachment {
                    path: path.display().to_string(),
                }],
            },
        );
        let params = &harness.last_request("session/prompt")["params"];
        assert!(
            params["prompt"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("<sheprd ")
        );
        assert_eq!(params["_meta"]["sheprd.promptTitle"], title);
    }
}

#[test]
fn a_sent_prompt_is_passed_on_for_herdr() {
    let mut harness = ready();
    prompt(&mut harness, 0, "fix the bug");
    assert_eq!(*harness.prompts.borrow(), ["fix the bug"]);
}

#[test]
fn a_queued_prompt_is_passed_on_when_it_is_sent() {
    let mut harness = ready();
    let id = prompt(&mut harness, 0, "first");
    harness.command(
        0,
        Command::Prompt {
            origin: None,
            text: "second".to_owned(),
            attachments: Vec::new(),
        },
    );
    assert_eq!(*harness.prompts.borrow(), ["first"]);
    harness.respond(id, json!({"stopReason": "end_turn"}));
    assert_eq!(*harness.prompts.borrow(), ["first", "second"]);
}

#[test]
fn a_refused_prompt_is_not_passed_on() {
    let mut harness = ready();
    harness.command(
        0,
        Command::Prompt {
            origin: None,
            text: "   ".to_owned(),
            attachments: Vec::new(),
        },
    );
    assert!(harness.prompts.borrow().is_empty());
}

#[test]
fn a_prompt_the_agent_never_got_is_not_passed_on() {
    let mut harness = ready();
    let (_, gone) = bounded(1);
    drop(std::mem::replace(&mut harness.agent, gone));
    harness.command(
        0,
        Command::Prompt {
            origin: None,
            text: "lost".to_owned(),
            attachments: Vec::new(),
        },
    );
    assert!(harness.prompts.borrow().is_empty());
}
