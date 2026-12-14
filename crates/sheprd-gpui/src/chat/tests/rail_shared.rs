//! The rail's Shared here section: what this chat sent, and no other, with
//! a way to the Library narrowed to it.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::{library::service::Service, sidebar::ActivityPanel};
use gpui::{Modifiers, TestAppContext};
use sheprd_chat_protocol::thread::{Thread, ThreadId};
use sheprd_client::ConnectTarget;
use sheprd_library::{Content, Host, Library};

#[gpui::test]
fn a_chat_lists_what_it_sent_and_opens_the_library_on_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library").join("library.sqlite3");
    let id = ThreadId::random();
    let mut library = Library::open(&path).unwrap();
    for (index, mut new) in crate::library::sample::items(&[]).into_iter().enumerate() {
        if index < 5 {
            new.source.session = id.to_string();
        }
        library.record(&Host::default(), new).unwrap();
    }
    cx.update(|cx| cx.set_global(Service::new(path)));

    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    view.update(cx, |view, _| view.config.sidebar_style.activity_bar = true);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Here they are.")];
    transcript.thread = Some(Thread::new(id, sheprd_chat_protocol::Agent::Claude));
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let _stream = attach_with(&view, &program, snapshot, cx);
    assert!(cx.debug_bounds("chat-rail-shared").is_none());
    view.update(cx, |view, cx| view.poll_library(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("chat-rail-shared").is_some());

    let all = cx.debug_bounds("chat-rail-shared-all").unwrap();
    cx.simulate_click(all.center(), Modifiers::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.activity_section(), Some(ActivityPanel::Library));
        let page = view.library.page.as_ref().unwrap();
        assert_eq!(page.filter.session, Some(id.to_string()));
        assert_eq!(page.items().len(), 5);
    });
}

/// A picture of `width`, which tells it apart once shown.
fn png(width: u32) -> Vec<u8> {
    let mut bytes = io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, 20, image::Rgba([30, 120, 200, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

#[gpui::test]
fn a_picture_opens_over_the_chat_and_the_arrows_browse_the_others(cx: &mut TestAppContext) {
    // More than the rail reads, newest first: the first is 20 wide.
    const PICTURES: usize = 30;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library").join("library.sqlite3");
    let id = ThreadId::random();
    let mut library = Library::open(&path).unwrap();
    let sample = crate::library::sample::items(&[]).remove(0);
    let mut ids = Vec::new();
    for index in 0..PICTURES {
        let mut new = sample.clone();
        new.at -= i64::try_from(index).unwrap() * 1_000;
        new.source.session = id.to_string();
        new.content = Content::Bytes(match index {
            // Not a picture, whatever it says.
            2 => b"broken".to_vec(),
            _ => png(20 + u32::try_from(index).unwrap()),
        });
        if index == 3 {
            new.mime = Some("image/svg+xml".into());
        }
        ids.push(library.record(&Host::default(), new).unwrap());
    }
    cx.update(|cx| cx.set_global(Service::new(path)));

    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Here they are.")];
    transcript.thread = Some(Thread::new(id, sheprd_chat_protocol::Agent::Claude));
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let _stream = attach_with(&view, &program, snapshot, cx);
    view.update(cx, |view, cx| view.poll_library(cx));
    cx.run_until_parked();
    poll(&view, &program, cx);

    let tile = |index: usize| -> &'static str {
        Box::leak(format!("chat-rail-shared-{}", ids[index]).into_boxed_str())
    };
    // Another chat's viewer holds the window's one read: this one waits,
    // and starts when that read ends.
    view.update(cx, |view, _| {
        view.library.picture = Some(view::viewer::Reading::elsewhere());
    });
    let first = cx.debug_bounds(tile(0)).unwrap();
    cx.simulate_click(first.center(), Modifiers::default());
    cx.run_until_parked();
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-viewer-loading").is_some());
    view.update(cx, |view, cx| {
        let reading = view.library.picture.take();
        assert!(
            reading.is_some(),
            "a waiting viewer leaves another chat's read alone"
        );
        view.start_waiting_read(Some("elsewhere"), cx);
    });
    let settle = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        poll(&view, &program, cx);
    };
    let width = |cx: &mut gpui::VisualTestContext| {
        cx.debug_bounds("chat-viewer-picture")
            .map(|picture| f32::from(picture.size.width))
    };
    settle(cx);
    assert_eq!(width(cx), Some(40.));
    assert!(cx.opened_url().is_none());

    // Right goes on as the rail does, and left comes back.
    cx.simulate_keystrokes("left right");
    settle(cx);
    assert_eq!(width(cx), Some(42.));

    // One that cannot be drawn says so, and can be opened elsewhere.
    cx.simulate_keystrokes("right");
    settle(cx);
    assert_eq!(width(cx), None);
    assert!(cx.debug_bounds("chat-viewer-failed").is_some());
    assert!(cx.debug_bounds("chat-viewer-open").is_some());

    // The fourth is no picture the viewer draws, so it is passed over.
    cx.simulate_keystrokes("right");
    settle(cx);
    assert_eq!(width(cx), Some(48.));

    // Browsing goes past what the rail holds, to the chat's last.
    for _ in 0..PICTURES {
        cx.simulate_keystrokes("right");
    }
    settle(cx);
    assert_eq!(width(cx), Some(98.));
    cx.simulate_keystrokes("left");
    settle(cx);
    assert_eq!(width(cx), Some(96.));

    cx.simulate_keystrokes("escape");
    cx.executor().advance_clock(crate::motion::LEAVE * 2);
    settle(cx);
    assert!(cx.debug_bounds("chat-viewer").is_none());

    // What the viewer cannot draw opens in its own program, as before.
    let other = cx.debug_bounds(tile(3)).unwrap();
    cx.simulate_click(other.center(), Modifiers::default());
    settle(cx);
    assert!(cx.debug_bounds("chat-viewer").is_none());
    assert!(cx.opened_url().unwrap().starts_with("file://"));
}

#[gpui::test]
fn html_pages_are_cards_with_how_they_showed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library").join("library.sqlite3");
    let id = ThreadId::random();
    let mut library = Library::open(&path).unwrap();
    let sample = crate::library::sample::items(&[])
        .into_iter()
        .find(|new| new.kind == sheprd_library::Kind::Mockup)
        .unwrap();
    let page = |html: &str| {
        let mut new = sample.clone();
        new.source.session = id.to_string();
        new.content = Content::Bytes(html.as_bytes().to_vec());
        new
    };
    let shown = library
        .record(&Host::default(), page("<h1>Merge now</h1>"))
        .unwrap();
    let unshown = library
        .record(&Host::default(), page("<h1>Not drawn yet</h1>"))
        .unwrap();
    assert_eq!(
        library.show_page(b"<h1>Merge now</h1>", &png(80)).unwrap(),
        1
    );
    cx.update(|cx| cx.set_global(Service::new(path)));

    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Here they are.")];
    transcript.thread = Some(Thread::new(id, sheprd_chat_protocol::Agent::Claude));
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let _stream = attach_with(&view, &program, snapshot, cx);
    view.update(cx, |view, cx| view.poll_library(cx));
    cx.run_until_parked();
    poll(&view, &program, cx);

    view.read_with(cx, |view, _| {
        let chat = view.chats.panes().next().unwrap();
        let thumbs = &view.chat_library(chat).unwrap().thumbs;
        assert!(thumbs.contains_key(&shown) && !thumbs.contains_key(&unshown));
    });
    for page in [shown, unshown] {
        let card = cx
            .debug_bounds(Box::leak(
                format!("chat-rail-shared-{page}").into_boxed_str(),
            ))
            .unwrap();
        assert_eq!(f32::from(card.size.height), 64., "a card, not a line");
    }

    // A page opens as a page, not in the picture viewer.
    let card = cx
        .debug_bounds(Box::leak(
            format!("chat-rail-shared-{unshown}").into_boxed_str(),
        ))
        .unwrap();
    cx.simulate_click(card.center(), Modifiers::default());
    cx.run_until_parked();
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-viewer").is_none());
    assert!(cx.opened_url().unwrap().ends_with(".html"));
}

#[gpui::test]
fn the_newest_link_with_a_card_shows_it_large_and_older_ones_small(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library").join("library.sqlite3");
    let id = ThreadId::random();
    let mut library = Library::open(&path).unwrap();
    let sample = crate::library::sample::items(&[])
        .into_iter()
        .find(|new| new.kind == sheprd_library::Kind::Link)
        .unwrap();
    let mut ids = Vec::new();
    for (index, url) in [
        "https://new.example/",
        "https://old.example/",
        "https://bare.example/",
    ]
    .into_iter()
    .enumerate()
    {
        let mut new = sample.clone();
        new.url = Some(url.into());
        new.at -= i64::try_from(index).unwrap() * 1_000;
        new.source.session = id.to_string();
        ids.push(library.record(&Host::default(), new).unwrap());
    }
    for url in ["https://new.example/", "https://old.example/"] {
        assert_eq!(library.show_link(url, &png(120)).unwrap(), 1);
    }
    cx.update(|cx| cx.set_global(Service::new(path)));

    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    view.update(cx, |view, _| view.config.chat.link_previews = false);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Here they are.")];
    transcript.thread = Some(Thread::new(id, sheprd_chat_protocol::Agent::Claude));
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let _stream = attach_with(&view, &program, snapshot, cx);
    view.update(cx, |view, cx| view.poll_library(cx));
    cx.run_until_parked();
    poll(&view, &program, cx);

    let bounds =
        |selector: &'static str, cx: &mut gpui::VisualTestContext| cx.debug_bounds(selector);
    let card = bounds("chat-rail-shared-link-card", cx).unwrap();
    assert_eq!(f32::from(card.size.height), 96.);
    let newest = cx
        .debug_bounds(Box::leak(
            format!("chat-rail-shared-{}", ids[0]).into_boxed_str(),
        ))
        .unwrap();
    assert!(newest.contains(&card.center()), "the newest link's card");
    let thumb = bounds("chat-rail-shared-link-thumb", cx).unwrap();
    let older = cx
        .debug_bounds(Box::leak(
            format!("chat-rail-shared-{}", ids[1]).into_boxed_str(),
        ))
        .unwrap();
    assert!(
        older.contains(&thumb.center()),
        "an older link's small card"
    );
    assert_eq!(f32::from(thumb.size.width), 56.);
}
