use super::*;

/// The daemon's usual fixture: workspace `w1` with chat `p1` and a shell in
/// each of `shells`.
fn layout(chat: bool, shells: &[&str]) -> Layout {
    let endpoint = sheprd_chat_protocol::EndpointId::random();
    let mut layout = crate::native::tests::layout(endpoint);
    let workspace = &mut layout.workspaces[0];
    if !chat {
        workspace.chats.clear();
    }
    let shell = workspace.terminals.remove(0);
    for pane in shells {
        let mut shell = shell.clone();
        shell.panes[0].pane = (*pane).to_owned();
        workspace.terminals.push(shell);
    }
    layout
}

/// What [`AGREE`] looks in a row at `layout` come to.
fn settled(finder: &mut Finder, layout: &Layout) -> Next {
    for _ in 1..AGREE {
        assert_eq!(finder.look(layout), Next::Wait);
    }
    finder.look(layout)
}

#[test]
fn a_finders_workspace_closes_once_its_chat_is_surely_gone() {
    // Known by its first id until the chat is listed under the kept one.
    let mut finder = Finder::new("core:new:/home/me".into(), "p1".into());
    assert_eq!(finder.look(&layout(true, &[])), Next::Wait);
    // A moment without it, as while Herdr reconnects, closes nothing.
    assert_eq!(finder.look(&Layout::default()), Next::Wait);
    assert_eq!(finder.look(&layout(true, &[])), Next::Wait);
    // The shell the chat was typed into is the chat's own pane.
    assert_eq!(
        settled(&mut finder, &layout(false, &["p1"])),
        Next::Close("w1".into())
    );
}

#[test]
fn a_workspace_the_person_uses_stays() {
    let mut finder = Finder::new("w1".into(), "gone".into());
    assert_eq!(settled(&mut finder, &layout(true, &[])), Next::Leave);
    let mut finder = Finder::new("w1".into(), "p1".into());
    assert_eq!(settled(&mut finder, &layout(false, &["p9"])), Next::Leave);
}

#[test]
fn one_already_closed_needs_nothing() {
    let mut finder = Finder::new("w1".into(), "p1".into());
    assert_eq!(settled(&mut finder, &Layout::default()), Next::Leave);
}

#[tokio::test]
async fn the_file_holds_what_the_phone_knew_and_goes_when_unread() {
    let places = "- Analytics · sheprd://chat/p1?on=ab12\n".to_owned();
    let request = Request {
        places: places.clone(),
        ask: true,
    };
    assert!(request.check().is_ok());
    let file = request.write().await.unwrap();
    let find: Find = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(find.places, places);
    assert!(find.ask, "a quick question stays one");
    assert!(find.prompt.is_empty(), "the phone sends it");
    let path = file.to_path_buf();
    drop(file);
    assert!(!path.exists());
    let long = Request {
        places: "x".repeat(MAX_PLACES + 1),
        ask: false,
    };
    assert!(long.check().is_err());
}
