use super::*;
use crate::SheprdWindow;
use gpui::{Entity, Modifiers, VisualTestContext};
use uuid::Uuid;

fn open(cx: &mut TestAppContext, path: PathBuf) -> (Entity<SheprdWindow>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(service::Service::new(path)));
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.sidebar_style.activity_bar = true;
        view.show_activity_panel(ActivityPanel::Library, window, cx);
        view.ensure_library_page(cx);
        view
    });
    cx.simulate_resize(size(px(1280.), px(800.)));
    draw(cx);
    (view, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, name: &str) {
    let bounds = cx
        .debug_bounds(Box::leak(name.to_owned().into_boxed_str()))
        .unwrap_or_else(|| panic!("missing {name}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    draw(cx);
}

#[gpui::test]
fn grid_and_inspector_browse_the_same_pictures(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let ids: Vec<Uuid> = loaded(&path)
        .listing
        .items
        .iter()
        .filter(|item| super::super::drawable(item))
        .map(|item| item.id)
        .collect();
    let (view, cx) = open(cx, path);
    let selected = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            view.library.page.as_ref().unwrap().selected.unwrap()
        })
    };
    click(cx, &format!("library-grid-preview-{}", ids[0]));
    assert!(cx.debug_bounds("library-viewer-picture").is_some());
    assert!(cx.opened_url().is_none());
    cx.simulate_keystrokes("left right");
    draw(cx);
    assert_eq!(selected(cx), ids[1]);
    click(cx, &format!("library-thumbnail-{}", ids[3]));
    assert_eq!(selected(cx), ids[3]);
    click(cx, "library-previous");
    assert_eq!(selected(cx), ids[2]);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("library-viewer").is_none());
    click(cx, &format!("library-inspector-preview-{}", ids[2]));
    cx.simulate_resize(size(px(420.), px(740.)));
    draw(cx);
    assert!(cx.debug_bounds("library-next").unwrap().right() <= px(420.));
    click(cx, "library-viewer-zoom");
    assert_eq!(
        cx.debug_bounds("library-viewer-picture").unwrap().size,
        size(px(640.), px(400.))
    );
    click(cx, "library-viewer-zoom");
    assert!(
        cx.debug_bounds("library-viewer-picture")
            .unwrap()
            .size
            .width
            <= px(420.)
    );
    click(cx, "library-viewer-close");
    assert!(cx.debug_bounds("library-tab-media").is_some());
    assert_eq!(selected(cx), ids[2]);
}

#[gpui::test]
fn a_pending_read_follows_the_last_selection_and_recovers_from_failure(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let mut db = Library::open(&path).unwrap();
    let mut entry = super::super::sample::items(&[]).remove(0);
    entry.at += 60_000;
    entry.content = sheprd_library::Content::Bytes(b"broken".to_vec());
    let broken = db.record(&Host::default(), entry).unwrap();
    let (view, cx) = open(cx, path);
    view.update(cx, |view, _| {
        view.library.picture = Some(crate::chat::view::viewer::Reading::elsewhere());
    });
    click(cx, &format!("library-grid-preview-{broken}"));
    assert!(cx.debug_bounds("library-viewer-loading").is_some());
    cx.simulate_keystrokes("right right left left");
    view.update(cx, |view, cx| {
        assert_eq!(view.pending_library_picture().unwrap().id, broken);
        view.library.picture = None;
        assert!(view.start_shared_read(None, cx));
    });
    draw(cx);
    assert!(cx.debug_bounds("library-viewer-failed").is_some());
    click(cx, "library-next");
    assert!(cx.debug_bounds("library-viewer-picture").is_some());
    assert!(cx.debug_bounds("library-viewer-failed").is_none());
}

#[gpui::test]
fn browsing_keeps_filters_and_loads_past_the_end_of_a_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let (view, cx) = open(cx, path.clone());
    let filter = Filter {
        session: Some("demo-Checkout polish".into()),
        ..Filter::default()
    };
    let first = model::read(&path, &filter, 1, &HashMap::new()).unwrap();
    assert!(first.listing.more);
    let id = first.listing.items[0].id;
    view.update(cx, |view, cx| {
        view.library.page.as_mut().unwrap().filter = filter.clone();
        view.show_library(first, cx);
    });
    draw(cx);
    click(cx, &format!("library-grid-preview-{id}"));
    cx.simulate_keystrokes("right right");
    draw(cx);
    view.read_with(cx, |view, _| {
        let page = view.library.page.as_ref().unwrap();
        assert_eq!(page.filter, filter);
        assert_ne!(page.selected, Some(id));
        assert_eq!(page.selected, page.items().last().map(|item| item.id));
    });
    cx.simulate_keystrokes("left");
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.library.page.as_ref().unwrap().selected, Some(id))
    });
}

#[gpui::test]
fn compact_details_and_escape_from_the_inspector(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let (view, cx) = open(cx, path);
    cx.simulate_resize(size(px(640.), px(740.)));
    draw(cx);
    click(cx, "library-compact");
    let id = view.read_with(cx, |view, _| {
        view.library.page.as_ref().unwrap().items()[2].id
    });
    click(cx, &format!("library-details-{id}"));
    assert!(cx.debug_bounds("library-back").is_some());
    assert!(cx.debug_bounds("library-viewer").is_none());
    click(cx, &format!("library-inspector-preview-{id}"));
    assert!(cx.debug_bounds("library-viewer-picture").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("library-back").is_none());
    assert!(cx.debug_bounds("library-compact").is_some());
    view.read_with(cx, |view, _| {
        assert_eq!(view.library.page.as_ref().unwrap().selected, Some(id))
    });
}

#[gpui::test]
fn sparse_pictures_append_older_items_once_and_skip_trailing_links(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let mut db = Library::open(&path).unwrap();
    let mut link = super::super::sample::items(&[]).remove(1);
    for n in 0..model::PAGE * 3 {
        link.at -= 1;
        link.url = Some(format!("https://example.com/spaced/{n}"));
        db.record(&Host::default(), link.clone()).unwrap();
    }
    link.at -= 10 * 24 * 60 * 60 * 1000;
    for n in 0..model::PAGE * 2 {
        link.at -= 1;
        link.url = Some(format!("https://example.com/trailing/{n}"));
        db.record(&Host::default(), link.clone()).unwrap();
    }
    let (view, cx) = open(cx, path);
    let (id, initial) = view.read_with(cx, |view, _| {
        let page = view.library.page.as_ref().unwrap();
        (page.items()[0].id, page.items().len())
    });
    click(cx, &format!("library-grid-preview-{id}"));
    view.read_with(cx, |view, _| {
        let page = view.library.page.as_ref().unwrap();
        assert!(page.items().len() > initial);
        assert_eq!(page.laid_out, initial);
        let listing = &page.loaded.as_ref().unwrap().listing;
        assert!(listing.more, "skip the tail after the last picture");
        assert_eq!(page.pictures.len(), listing.counts.media as usize);
        assert!(
            page.items()
                .windows(2)
                .all(|pair| (pair[0].at, pair[0].id) > (pair[1].at, pair[1].id))
        );
    });
    cx.simulate_keystrokes("right escape");
    draw(cx);
    view.read_with(cx, |view, _| {
        let page = view.library.page.as_ref().unwrap();
        assert_eq!(page.laid_out, page.items().len());
        assert_ne!(page.selected, Some(id));
    });
}

#[gpui::test]
fn a_late_picture_is_retired_when_the_viewer_is_gone(cx: &mut TestAppContext) {
    use std::sync::{Arc, atomic::AtomicBool};
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let picture = &loaded(&path).listing.items[0];
    let drawn = service::picture(&path, &[], picture, &AtomicBool::new(false)).unwrap();
    let texture = Arc::downgrade(&drawn.texture);
    let (view, cx) = open(cx, path);
    view.update(cx, |view, cx| {
        view.finish_library_picture(picture.id, Ok(drawn), cx);
        assert!(texture.upgrade().is_some(), "queued for deferred release");
    });
    draw(cx);
    assert!(texture.upgrade().is_none());
}
