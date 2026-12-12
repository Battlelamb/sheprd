use super::*;
use crate::control::{
    Response,
    labels::{Edit, Target},
};

#[tokio::test]
async fn labels_follow_home_subscriptions_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let layout = layout(EndpointId::random());
    let state = offline(dir.path(), layout.clone());
    let mut session = Session::start(state.clone());
    session
        .send(ClientMessage::Subscribe {
            background: false,
            drafts: false,
            auth: false,
            changes: false,
            view: wire::View::Home,
            since: None,
            size: None,
        })
        .await;
    assert!(matches!(session.next().await, ServerMessage::Home { .. }));
    let stop = tokio::sync::watch::channel(false).0;
    let edit = |id: &str, worktree, change| {
        let response = crate::server::answer_for_tests(
            &state,
            &stop,
            crate::control::Request::Labels {
                target: Target::Pane(id.into()),
                worktree,
                edit: change,
            },
        );
        let Response::Labels { tags } = response else {
            panic!("unexpected {response:?}")
        };
        tags
    };
    assert_eq!(edit("p1", true, Edit::Add("Release".into())), ["Release"]);
    let ServerMessage::Home { home: updated } = session.next().await else {
        panic!("expected home")
    };
    assert_eq!(updated.workspaces[0].labels, ["Release"]);
    assert_eq!(edit("p1", false, Edit::Add("release".into())), ["release"]);
    assert_eq!(edit("p2", false, Edit::Add("triage".into())), ["triage"]);
    assert_eq!(
        edit(
            "p1",
            false,
            Edit::Rename {
                old: "Release".into(),
                new: "UI".into()
            }
        ),
        ["UI"]
    );
    assert!(edit("p2", true, Edit::Remove("RELEASE".into())).is_empty());
    let reloaded = offline(dir.path(), layout);
    let row = &home(&reloaded, &DeviceId("test".into())).workspaces[0];
    assert!(row.labels.is_empty());
    assert_eq!(row.chats[0].labels, ["UI"]);
    assert_eq!(row.terminals[0].agent.as_ref().unwrap().labels, ["triage"]);
}

#[tokio::test]
async fn concurrent_labels_keep_both_edits_and_ignore_other_boots() {
    let dir = tempfile::tempdir().unwrap();
    let mut layout = layout(EndpointId::random());
    let state = offline(dir.path(), layout.clone());
    let add = |tag: &'static str| {
        let state = state.clone();
        tokio::task::spawn_blocking(move || {
            state.labels.answer(
                &state.hub,
                Target::Pane("p2".into()),
                false,
                Edit::Add(tag.into()),
            )
        })
    };
    let (one, two) = tokio::join!(add("UI"), add("API"));
    for answer in [one, two] {
        assert!(matches!(answer.unwrap(), Response::Labels { .. }));
    }
    let device = DeviceId("test".into());
    let current = home(&state, &device);
    let mut tags = current.workspaces[0].terminals[0]
        .agent
        .as_ref()
        .unwrap()
        .labels
        .clone();
    tags.sort();
    assert_eq!(tags, ["API", "UI"]);
    layout.workspaces[0].terminals[0]
        .agent
        .as_mut()
        .unwrap()
        .boot = "new boot".into();
    let rebooted = offline(dir.path(), layout);
    let current = home(&rebooted, &device);
    assert!(
        current.workspaces[0].terminals[0]
            .agent
            .as_ref()
            .unwrap()
            .labels
            .is_empty()
    );
}

#[tokio::test]
async fn unlisted_agents_do_not_share_worktree_labels() {
    let dir = tempfile::tempdir().unwrap();
    let mut layout = layout(EndpointId::random());
    let mut checkout = layout.workspaces[0].clone();
    checkout.chats.clear();
    checkout.terminals.clear();
    // Both rows advertise /work, even though the unlisted terminal is elsewhere.
    let unlisted = &mut layout.workspaces[0];
    unlisted.id = "core:terminals".into();
    unlisted.terminals[0].cwd = Some("/elsewhere".into());
    unlisted.terminals[0].panes[0].cwd = Some("/elsewhere".into());
    layout.workspaces.push(checkout);
    let state = offline(dir.path(), layout);
    let add = |target, worktree, name: &str| {
        state
            .labels
            .answer(&state.hub, target, worktree, Edit::Add(name.into()))
    };
    assert!(matches!(
        add(Target::Workspace("w1".into()), true, "Release"),
        Response::Labels { .. }
    ));
    for target in [
        Target::Workspace("core:terminals".into()),
        Target::Pane("p1".into()),
        Target::Pane("p2".into()),
    ] {
        assert!(matches!(add(target, true, "Mixed"), Response::Error { .. }));
    }
    assert!(matches!(
        add(Target::Pane("p2".into()), false, "Review"),
        Response::Labels { .. }
    ));
    let home = home(&state, &DeviceId("test".into()));
    let group = home
        .workspaces
        .iter()
        .find(|w| w.id == "core:terminals")
        .unwrap();
    assert!(group.labels.is_empty());
    assert_eq!(
        group.terminals[0].agent.as_ref().unwrap().labels,
        ["Review"]
    );
    assert_eq!(
        home.workspaces
            .iter()
            .find(|w| w.id == "w1")
            .unwrap()
            .labels,
        ["Release"]
    );
}

#[tokio::test]
async fn worktree_labels_are_shared_by_checkout_within_a_wsl_distribution() {
    let dir = tempfile::tempdir().unwrap();
    let mut layout = layout(EndpointId::random());
    let native = &layout.workspaces[0];
    let mut workspaces = vec![native.clone()];
    for session in ["dev@Ubuntu", "review@Ubuntu", "dev@Debian"] {
        let mut workspace = native.clone();
        workspace.id = format!("herdr:{session}:w1");
        workspace.session = Some(session.into());
        workspace.chats.clear();
        workspace.terminals.clear();
        workspaces.push(workspace);
    }
    layout.workspaces = workspaces;
    let state = offline(dir.path(), layout);
    let response = state.labels.answer(
        &state.hub,
        Target::Workspace("herdr:dev@Ubuntu:w1".into()),
        true,
        Edit::Add("Release".into()),
    );
    assert!(matches!(response, Response::Labels { .. }));
    let home = home(&state, &DeviceId("test".into()));
    assert_eq!(home.workspaces.len(), 4);
    for workspace in home.workspaces {
        match workspace.id.as_str() {
            "herdr:dev@Ubuntu:w1" | "herdr:review@Ubuntu:w1" => {
                assert_eq!(workspace.labels, ["Release"])
            }
            "w1" | "herdr:dev@Debian:w1" => assert!(workspace.labels.is_empty()),
            id => panic!("unexpected workspace {id}"),
        }
    }
}

#[tokio::test]
async fn phone_edits_both_label_scopes_atomically_and_checks_the_snapshot() {
    use crate::web::tests::{ORIGIN, post, send, signed_in};
    use axum::http::{HeaderValue, StatusCode, header};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let state = offline(dir.path(), layout(EndpointId::random()));
    let (device, token) = signed_in(&state, 1);
    let request = |body, authorized| {
        let mut req = post("/api/v2/labels", body);
        req.headers_mut()
            .insert(header::ORIGIN, HeaderValue::from_static(ORIGIN));
        if authorized {
            req.headers_mut().insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
            );
        }
        req
    };
    let initial = home(&state, &device);
    let target = &initial.workspaces[0].terminals[0]
        .agent
        .as_ref()
        .unwrap()
        .label_target;
    let mut edit = json!({
        "workspace":"w1", "pane":"p2", "cwd":"/work",
        "target":target,
        "agent":{"before":[], "after":["  Release ","release"]},
        "worktree":{"before":[], "after":["Widgets"]}
    });
    let changed = state.labels.subscribe();
    assert_eq!(
        send(&state, request(edit.clone(), false)).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert!(!changed.has_changed().unwrap());
    assert_eq!(
        send(&state, request(edit.clone(), true)).await.0,
        StatusCode::OK
    );
    assert!(changed.has_changed().unwrap());
    let row = &home(&state, &device).workspaces[0];
    assert_eq!(row.labels, ["Widgets"]);
    assert_eq!(row.terminals[0].agent.as_ref().unwrap().labels, ["Release"]);
    assert!(row.chats[0].labels.is_empty());
    // Retrying a lost response succeeds. A stale or invalid second section
    // cannot clear the first one.
    assert_eq!(
        send(&state, request(edit.clone(), true)).await.0,
        StatusCode::OK
    );
    edit["agent"] = json!({"before":["Release"],"after":[]});
    edit["worktree"]["after"] = json!(["Review"]);
    assert_eq!(
        send(&state, request(edit.clone(), true)).await.0,
        StatusCode::CONFLICT
    );
    edit["worktree"] = json!({"before":["Widgets"],"after":["bad\nlabel"]});
    assert_eq!(
        send(&state, request(edit.clone(), true)).await.0,
        StatusCode::BAD_REQUEST
    );
    edit["worktree"]["after"] = json!(["1", "2", "3", "4", "5", "6", "7", "8", "9"]);
    assert_eq!(
        send(&state, request(edit.clone(), true)).await.0,
        StatusCode::BAD_REQUEST
    );
    let row = &home(&state, &device).workspaces[0];
    assert_eq!(row.terminals[0].agent.as_ref().unwrap().labels, ["Release"]);
    assert_eq!(row.labels, ["Widgets"]);
    edit["worktree"] = json!(null);
    edit["cwd"] = json!("/moved");
    assert_eq!(
        send(&state, request(edit.clone(), true)).await.0,
        StatusCode::CONFLICT
    );
    edit["cwd"] = json!("/work");
    assert_eq!(send(&state, request(edit, true)).await.0, StatusCode::OK);
    let row = &home(&state, &device).workspaces[0];
    assert!(row.terminals[0].agent.as_ref().unwrap().labels.is_empty());
    assert_eq!(row.labels, ["Widgets"]);
}

#[tokio::test]
async fn phone_rejects_reused_panes_before_either_label_list_changes() {
    use crate::web::tests::{ORIGIN, post, send, signed_in};
    use axum::http::{HeaderValue, StatusCode, header};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let old = offline(dir.path(), layout(EndpointId::random()));
    let draft = home(&old, &DeviceId("test".into()));
    let space = &draft.workspaces[0];
    let chat = &space.chats[0].label_target;
    let terminal = &space.terminals[0].agent.as_ref().unwrap().label_target;

    // Both agents have empty labels before and after the restart.
    let mut next = layout(EndpointId::random());
    next.workspaces[0].terminals[0].agent.as_mut().unwrap().boot = "new boot".into();
    let state = offline(dir.path(), next);
    let (_, token) = signed_in(&state, 1);
    let changed = state.labels.subscribe();
    let change = json!({"before":[], "after":["Review"]});
    for (pane, target, agent) in [
        ("p1", Some(chat), Some(&change)),
        ("p2", Some(terminal), Some(&change)),
        ("p2", Some(terminal), None),
        ("p1", None, Some(&change)),
    ] {
        let mut req = post(
            "/api/v2/labels",
            json!({
                "workspace":"w1", "pane":pane, "cwd":"/work",
                "target":target, "agent":agent, "worktree":change
            }),
        );
        req.headers_mut()
            .insert(header::ORIGIN, HeaderValue::from_static(ORIGIN));
        req.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        assert_eq!(send(&state, req).await.0, StatusCode::CONFLICT);
    }
    assert!(!changed.has_changed().unwrap());
    assert!(state.labels.current().is_empty());
}
