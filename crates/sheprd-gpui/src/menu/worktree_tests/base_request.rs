//! The branch form's chosen base reaches Herdr 1's `worktree.create` as the
//! full commit the dropdown showed.
use super::*;
use crate::repo_items::{Bases, Commit, Tip};

const MAIN: &str = "1111111111111111111111111111111111111111";
const FEATURE: &str = "2222222222222222222222222222222222222222";

#[gpui::test]
fn the_created_worktree_starts_from_the_commit_shown(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use serde_json::{Value, json};
    use sheprd_client::{
        ConnectOptions, ConnectTarget, Method, Stream, connect_with_connector,
        protocol::{endpoint::*, *},
    };
    use std::time::Duration;
    let (stream, mut server) = Stream::pair().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let client = connect_with_connector(
        ConnectTarget::Socket("/unused".into()),
        ConnectOptions::default(),
        true,
        move |_, _| Ok(stream),
    )
    .unwrap();
    assert!(matches!(
        read_message(&mut server, MAX_FRAME_SIZE).unwrap(),
        ClientMessage::EndpointControl { .. }
    ));
    let mut welcome: Value = serde_json::from_str(include_str!(
        "../../../../sheprd-protocol/tests/fixtures/endpoint-welcome-v1.json"
    ))
    .unwrap();
    welcome["methods"] = json!(["worktree.list", "worktree.create", "workspace.focus"]);
    let snapshot: ClientShellSnapshot = serde_json::from_str(include_str!(
        "../../../../sheprd-protocol/tests/fixtures/endpoint-snapshot-v1.json"
    ))
    .unwrap();
    for (kind, data) in [
        (ENDPOINT_WELCOME_KIND, welcome.to_string()),
        (
            ENDPOINT_SNAPSHOT_KIND,
            serde_json::to_string(&snapshot).unwrap(),
        ),
    ] {
        write_message(
            &mut server,
            &ServerMessage::EndpointControl {
                kind: kind.into(),
                data,
            },
            MAX_GRAPHICS_FRAME_SIZE,
        )
        .unwrap();
    }
    let connected = client.events.recv_timeout(Duration::from_secs(3)).unwrap();
    let snapshot_event = client.events.recv_timeout(Duration::from_secs(3)).unwrap();
    // No terminal render tree: it would enqueue unrelated resize requests.
    struct Fixture(Entity<SheprdWindow>);
    impl gpui::Render for Fixture {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
        }
    }
    let (fixture, cx) = cx.add_window_view(|window, cx| {
        Fixture(cx.new(|cx| sidebar::layout_tests::fixture_window(window, cx)))
    });
    let view = fixture.update(cx, |fixture, _| fixture.0.clone());
    let commit = |hash: &str| Commit::parse(hash).unwrap();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.apply(connected);
            view.live.apply(snapshot_event);
            std::sync::Arc::make_mut(view.live.snapshot.as_mut().unwrap()).workspaces =
                sidebar::layout_tests::snapshot(7).workspaces;
            view.endpoints[0].connection.handle = Some(client.handle.clone());
            *view.endpoints[0].connection.inbox.lock().unwrap() = view.live.clone();
            view.open_workspace_menu("w3", Default::default(), window, cx);
            view.core_terminals.hub = crate::core_terminals::Hub::without_core_for_test();
            view.open_workspace_dialog(WorkspaceAction::NewWorktree, window, cx);
            // A fresh picker, so the fixture's own failed listing plays no part.
            let source = view.menu.worktree.as_mut().unwrap();
            source.base = crate::menu::worktree_base::BasePicker::new(None, cx);
            let picker = &mut source.base;
            assert_eq!(picker.want("feature".into()), None);
            picker.listed(Ok(Bases {
                head: Some(commit(MAIN)),
                head_branch: Some("main".into()),
                branches: vec![
                    Tip {
                        name: "feature".into(),
                        commit: commit(FEATURE),
                    },
                    Tip {
                        name: "main".into(),
                        commit: commit(MAIN),
                    },
                ],
            }));
        });
    });
    let branch = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.menu.creation = None;
            // The dialog closes once the creation is asked for.
            let branch = view.menu.input.as_ref().unwrap().text.clone();
            view.submit_workspace_dialog(window, cx);
            assert!(view.menu.error.is_none(), "{:?}", view.menu.error);
            assert!(view.menu.page.is_none());
            branch
        })
    });
    // The dialog also lists the repository's checkouts on opening, and one
    // request is in flight at a time, so each one is answered.
    let request = loop {
        let ClientMessage::ClientShellEndpointRequest { request, .. } =
            read_message(&mut server, MAX_FRAME_SIZE).unwrap()
        else {
            continue;
        };
        let request: Value = serde_json::from_str(&request).unwrap();
        let id = request["id"].as_str().unwrap();
        let response = json!({"id": id, "error": {"code": "fixture", "message": "unused"}});
        write_message(
            &mut server,
            &ServerMessage::ClientShellEndpointResponseChunk {
                boot_id: snapshot.boot_id.clone(),
                request_id: id.into(),
                final_chunk: true,
                data: serde_json::to_vec(&response).unwrap(),
            },
            MAX_GRAPHICS_FRAME_SIZE,
        )
        .unwrap();
        if request["method"] == Method::WorktreeCreate.as_str() {
            break request;
        }
    };
    assert_eq!(
        request["params"],
        json!({"workspace_id": "w3", "base": FEATURE, "focus": false,
            "trust_repository": false, "branch": branch})
    );
    client.handle.disconnect();
}
