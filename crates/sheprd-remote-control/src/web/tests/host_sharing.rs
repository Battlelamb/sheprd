use super::{terminal::authorized, *};
use crate::control::{
    self,
    host_sharing::{Action, Answer, Poll, Session},
};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

const API: &str = "/api/v2/host-sharing";

fn exchange(state: &Shared, poll: Poll) -> control::Response {
    let (stop, _) = tokio::sync::watch::channel(false);
    crate::server::answer_for_tests(state, &stop, control::Request::HostSharing(Box::new(poll)))
}

#[tokio::test]
async fn only_the_selected_phone_can_review_the_current_request_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (device, key) = signed_in(&state, 5);
    let (_, other) = signed_in(&state, 6);
    let id = Uuid::new_v4();
    let epoch = Uuid::new_v4();
    let mut poll = Poll {
        device,
        epoch,
        ended: false,
        answer: None,
        session: Some(Session {
            id,
            label: "Demo".into(),
            control: true,
            active: false,
        }),
    };
    let mut changed = state.host_sharing.watch();
    let start = {
        let state = state.clone();
        let poll = poll.clone();
        tokio::task::spawn_blocking(move || exchange(&state, poll))
    };
    tokio::time::timeout(Duration::from_secs(2), changed.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(send(&state, get(API)).await.0, StatusCode::UNAUTHORIZED);
    for (token, expected) in [(&key, json!(id)), (&other, Value::Null)] {
        let (_, _, body) = send(&state, authorized(get("/api/v2/home"), token)).await;
        let home: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(home["host_request"], expected);
        let (_, _, body) = send(&state, authorized(get(API), token)).await;
        let status: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(status["session"]["id"], expected);
    }
    let approve =
        |token: &str, id: Uuid| authorized(post(API, json!({"op":"allow","id":id})), token);
    assert_eq!(
        send(&state, approve(&other, id)).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        send(&state, approve(&key, Uuid::new_v4())).await.0,
        StatusCode::CONFLICT
    );
    let frame = || authorized(get(&format!("{API}/frame?id={id}")), &key);
    assert_eq!(send(&state, frame()).await.0, StatusCode::CONFLICT);
    let decision = {
        let state = state.clone();
        let req = approve(&key, id);
        tokio::spawn(async move { send(&state, req).await })
    };
    let control::Response::HostSharing { ask: Some(task) } = start.await.unwrap() else {
        panic!("no approval")
    };
    assert_eq!(task.action, Action::Allow { id });
    poll.session.as_mut().unwrap().active = true;
    poll.answer = Some(Answer {
        ticket: task.ticket,
        ok: true,
        frame: None,
    });
    let follow = {
        let state = state.clone();
        let poll = poll.clone();
        tokio::task::spawn_blocking(move || exchange(&state, poll))
    };
    assert_eq!(decision.await.unwrap().0, StatusCode::OK);
    assert_eq!(
        send(&state, approve(&key, id)).await.0,
        StatusCode::CONFLICT
    );
    let stop = |epoch: Uuid| authorized(post(API, json!({"op":"stop","epoch":epoch})), &key);
    assert_eq!(
        send(&state, stop(Uuid::new_v4())).await.0,
        StatusCode::CONFLICT
    );
    let (stopped, ()) = tokio::join!(send(&state, stop(epoch)), async {
        let control::Response::HostSharing { ask: Some(task) } = follow.await.unwrap() else {
            panic!("no stop")
        };
        assert_eq!(task.action, Action::Stop { epoch });
        poll.ended = true;
        poll.answer = Some(Answer {
            ticket: task.ticket,
            ok: true,
            frame: None,
        });
        assert_eq!(
            exchange(&state, poll),
            control::Response::HostSharing { ask: None }
        );
    });
    assert_eq!(stopped.0, StatusCode::OK);
    assert_eq!(send(&state, frame()).await.0, StatusCode::CONFLICT);
}
