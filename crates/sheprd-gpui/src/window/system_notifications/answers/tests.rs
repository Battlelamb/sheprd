use super::*;
use sheprd_chat_protocol::{PermissionOption, Question, QuestionOption};
use uuid::Uuid;

fn option(id: &str, kind: PermissionKind, name: &str) -> PermissionOption {
    PermissionOption {
        id: id.into(),
        kind,
        name: name.into(),
    }
}

fn permission(options: Vec<PermissionOption>, question: Option<Question>) -> Permission {
    Permission {
        call_id: None,
        id: PermissionId(4),
        options,
        question,
        guest: None,
        title: "Run git push".into(),
    }
}

fn question(multiple: bool, labels: &[&str]) -> Question {
    Question {
        file_token: None,
        header: None,
        multiple,
        options: labels
            .iter()
            .map(|label| QuestionOption {
                description: None,
                label: (*label).into(),
            })
            .collect(),
        text: "Which branch?".into(),
    }
}

fn target() -> ChatTarget {
    ChatTarget {
        endpoint: sheprd_chat_protocol::EndpointId::random(),
        existing: None,
        pane_id: "core:t-1".into(),
        route: crate::chat::Route::Local,
        surface: crate::chat::Surface::Herdr,
    }
}

const EPOCH: Option<Uuid> = Some(Uuid::nil());

fn labels(answers: &[Answer]) -> Vec<&str> {
    answers.iter().map(|answer| answer.label.as_str()).collect()
}

#[test]
fn a_permission_is_allowed_once_or_denied() {
    let answers = answers(&permission(
        vec![
            option("always", PermissionKind::AllowAlways, "Always allow"),
            option("no", PermissionKind::RejectOnce, "Deny"),
            option("once", PermissionKind::AllowOnce, "Allow"),
        ],
        None,
    ));
    assert_eq!(labels(&answers), ["Allow", "Deny"]);
    assert_eq!(
        answers[1].command,
        Command::Answer {
            option: "no".into(),
            permission: PermissionId(4),
        }
    );
    // Only what the agent offers: no allow, no allow button.
    let answers = answers_of(vec![option("no", PermissionKind::RejectAlways, "Never")]);
    assert_eq!(labels(&answers), ["Never"]);
}

fn answers_of(options: Vec<PermissionOption>) -> Vec<Answer> {
    answers(&permission(options, None))
}

#[test]
fn a_question_offers_its_first_choices_unless_it_takes_several() {
    let answers = answers(&permission(
        Vec::new(),
        Some(question(false, &["main", "  release\n  branch ", "dev"])),
    ));
    // Option names are untrusted and shown on one short line.
    assert_eq!(labels(&answers), ["main", "release branch"]);
    assert_eq!(
        answers[0].command,
        Command::AnswerQuestion {
            answers: vec!["main".into()],
            permission: PermissionId(4),
        }
    );
    let several = permission(Vec::new(), Some(question(true, &["a", "b"])));
    assert!(super::answers(&several).is_empty());
}

#[test]
fn buttons_name_their_answers_then_open() {
    let request = Request {
        nonce: 7,
        chat: "core:t-1".into(),
        target: target(),
        epoch: Uuid::nil(),
        permission: PermissionId(4),
        answers: answers_of(vec![
            option("once", PermissionKind::AllowOnce, "Allow"),
            option("no", PermissionKind::RejectOnce, "Deny"),
        ]),
    };
    let actions = actions(&request);
    let ids: Vec<&str> = actions.iter().map(|action| action.id.as_ref()).collect();
    // Each button names its request, so a replaced banner answers nothing.
    assert_eq!(ids, ["answer:7:0", "answer:7:1", OPEN]);
    assert_eq!(parse("answer:7:1"), Some((7, 1)));
    assert_eq!(parse("answer:1"), None);
    assert_eq!(parse(OPEN), None);
    assert_eq!(parse("answer:7:x"), None);
}

#[test]
fn guests_and_read_only_chats_are_answered_in_the_chat() {
    let mut transcript = Transcript::default();
    let mut request = permission(
        vec![option("once", PermissionKind::AllowOnce, "Allow")],
        None,
    );
    transcript.permissions.push(request.clone());
    let pending = Pending::of("core:t-1", &target(), EPOCH, &transcript).unwrap();
    assert_eq!(pending.ask(), Ask::Approval("Run git push"));
    let offered = pending.request.unwrap();
    assert_eq!(offered.answers.len(), 1);
    assert_eq!(Some(offered.epoch), EPOCH);
    // Every request offered gets its own nonce.
    let again = Pending::of("core:t-1", &target(), EPOCH, &transcript)
        .unwrap()
        .request
        .unwrap();
    assert_ne!(again.nonce, offered.nonce);
    // A session run not known yet: no buttons, as a press could not tell
    // this run's request from a later one's.
    let unknown = Pending::of("core:t-1", &target(), None, &transcript).unwrap();
    assert_eq!(unknown.ask(), Ask::Approval("Run git push"));
    assert!(unknown.request.is_none());
    transcript.read_only = true;
    assert!(
        Pending::of("core:t-1", &target(), EPOCH, &transcript)
            .unwrap()
            .request
            .is_none()
    );
    transcript.read_only = false;
    request.guest = Some(Box::new(sheprd_chat_protocol::GuestPrompt {
        guest: sheprd_chat_protocol::Guest::new("Bob", "relay"),
        text: "hi".into(),
    }));
    transcript.permissions = vec![request];
    assert!(
        Pending::of("core:t-1", &target(), EPOCH, &transcript)
            .unwrap()
            .request
            .is_none()
    );
    // A question shows its own text.
    transcript.permissions = vec![permission(Vec::new(), Some(question(false, &["a"])))];
    let pending = Pending::of("core:t-1", &target(), EPOCH, &transcript).unwrap();
    assert_eq!(pending.ask(), Ask::Question("Which branch?"));
    // Nothing waits: nothing to show.
    transcript.permissions.clear();
    assert!(Pending::of("core:t-1", &target(), EPOCH, &transcript).is_none());
}
