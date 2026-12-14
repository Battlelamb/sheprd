use super::{
    Act,
    model::{self, Row},
    purge::AGES,
    service,
};
use crate::{
    menu::Page as MenuPage,
    sidebar::{
        ActivityPanel,
        layout_tests::{SidebarFixture, fixture_window, full_draw},
    },
};
use gpui::{AppContext as _, TestAppContext, px, size};
use sheprd_library::{Filter, Host, Kind, Library, MAX_LIMIT};
use std::{collections::HashMap, path::PathBuf};

fn library(dir: &std::path::Path) -> PathBuf {
    let path = dir.join("library").join("library.sqlite3");
    let mut library = Library::open(&path).unwrap();
    let host = Host {
        id: "here".into(),
        label: "studio".into(),
    };
    for new in super::sample::items(&["storefront".into()]) {
        library.record(&host, new).unwrap();
    }
    path
}

fn loaded(path: &std::path::Path) -> model::Loaded {
    model::read(path, &Filter::default(), model::PAGE, &HashMap::new()).unwrap()
}

#[test]
fn rows_group_by_day_with_cards_before_files_and_links() {
    let dir = tempfile::tempdir().unwrap();
    let items = loaded(&library(dir.path())).listing.items;
    let rows = model::rows(&items, 3);
    assert!(matches!(rows[0], Row::Day { .. }));
    let mut seen = model::items_in(&rows, 0..rows.len());
    seen.sort_unstable();
    assert_eq!(seen, (0..items.len()).collect::<Vec<_>>());
    let days: usize = rows
        .iter()
        .map(|row| match row {
            Row::Day { count, .. } => *count,
            _ => 0,
        })
        .sum();
    assert_eq!(days, items.len());
    for pair in rows.windows(2) {
        assert!(!matches!(pair, [Row::Line(_), Row::Cards(_)]), "{pair:?}");
    }
    for row in &rows {
        if let Row::Cards(cards) = row {
            assert!(cards.len() <= 3);
            assert!(
                cards
                    .iter()
                    .all(|card| matches!(items[*card].kind, Kind::Media | Kind::Mockup))
            );
        }
    }
    assert!(model::rows(&[], 3).is_empty());
    assert!(model::items_in(&rows, 900..901).is_empty());
}

#[test]
fn columns_fit_the_width() {
    assert_eq!(model::columns(0., false), 1);
    assert_eq!(model::columns(-40., false), 1);
    assert_eq!(model::columns(860., false), 4);
    assert!(model::columns(860., true) > 4);
    assert!(model::columns(1e9, true) <= 12);
}

#[test]
fn many_items_are_read_past_one_listing() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let mut library = Library::open(&path).unwrap();
    let mut template = super::sample::items(&[]).remove(1);
    for number in 0..MAX_LIMIT + 20 {
        template.url = Some(format!("https://example.com/{number}"));
        library.record(&Host::default(), template.clone()).unwrap();
    }
    let read = model::read(&path, &Filter::default(), MAX_LIMIT + 10, &HashMap::new()).unwrap();
    assert!(read.listing.items.len() >= MAX_LIMIT + 10);
}

#[test]
fn a_file_opens_under_its_name_and_a_purge_counts_before_it_removes() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let items = loaded(&path).listing.items;
    let file = items.iter().find(|item| item.kind == Kind::File).unwrap();
    let opened = service::file(&path, &[], file).unwrap();
    assert_eq!(opened.file_name().unwrap(), "latency-report.csv");
    let page = items.iter().find(|item| item.kind == Kind::Mockup).unwrap();
    let opened = service::file(&path, &[], page).unwrap();
    assert_eq!(opened.extension().unwrap(), "html");

    let count = |dry_run| {
        let swept = service::purge(&path, true, &[], i64::MAX, dry_run);
        assert!(swept.len() == 1 && swept[0].0.is_none());
        *swept[0].1.as_ref().unwrap()
    };
    let counted = count(true);
    assert!(counted.files > 0);
    assert!(service::file(&path, &[], file).is_ok());
    assert_eq!(count(false), counted);
    assert!(matches!(
        service::file(&path, &[], file),
        Err(super::Error::Library(sheprd_library::Error::Gone))
    ));
    assert_eq!(loaded(&path).listing.items.len(), items.len());
}

#[test]
fn a_picture_is_read_at_full_size_unless_it_was_called_off() {
    use std::sync::atomic::AtomicBool;
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let items = loaded(&path).listing.items;
    let picture = items.iter().find(|item| item.kind == Kind::Media).unwrap();
    let drawn = service::picture(&path, &[], picture, &AtomicBool::new(false)).unwrap();
    assert_eq!((drawn.width, drawn.height), (640., 400.));
    assert!(drawn.encoded.is_some());
    assert!(matches!(
        service::picture(&path, &[], picture, &AtomicBool::new(true)),
        Err(super::Error::Cancelled)
    ));
    let file = items.iter().find(|item| item.kind == Kind::File).unwrap();
    assert!(matches!(
        service::picture(&path, &[], file, &AtomicBool::new(false)),
        Err(super::Error::Picture(_))
    ));
}

#[test]
fn an_item_on_a_machine_that_is_gone_says_so() {
    let (there, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let there = Library::open(&library(there.path())).unwrap();
    let path = here.path().join("library").join("library.sqlite3");
    let mut mine = Library::open(&path).unwrap();
    mine.import("ssh:studio", there.export(None, 0).unwrap())
        .unwrap();
    let items = loaded(&path).listing.items;
    let file = items.iter().find(|item| item.kind == Kind::File).unwrap();
    assert!(matches!(
        service::file(&path, &[], file),
        Err(super::Error::NotConnected { host }) if host == "studio"
    ));
}

#[gpui::test]
fn the_section_lays_out_selects_and_asks_before_purging(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    cx.update(|cx| cx.set_global(service::Service::new(path.clone())));
    let shown = loaded(&path);
    let (fixture, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = fixture_window(window, cx);
            view.config.sidebar_style.activity_bar = true;
            view.activity.panel = ActivityPanel::Library;
            view.ensure_library_page(cx);
            view.show_library(shown, cx);
            view
        });
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        SidebarFixture(view)
    });
    let view = cx.update(|_, cx| fixture.read(cx).0.clone());
    for width in [420., 700., 1400.] {
        cx.simulate_resize(size(px(width), px(800.)));
        for _ in 0..3 {
            cx.update(|window, cx| full_draw(window, cx).clear(cx));
            cx.run_until_parked();
        }
        let section = cx.debug_bounds("library-section").unwrap();
        assert!(section.right() <= px(width), "{section:?}");
        assert_eq!(cx.debug_bounds("library-inspector").is_some(), width > 900.);
        assert!(cx.debug_bounds("library-tab-link").unwrap().right() <= px(width));
    }

    let second = view.read_with(cx, |view, _| {
        let page = view.library.page.as_ref().unwrap();
        assert!(page.columns > 2);
        page.items()[2].clone()
    });
    let name: &'static str = Box::leak(format!("library-card-{}", second.id).into_boxed_str());
    let card = cx.debug_bounds(name).unwrap();
    // The caption selects the card without opening its picture.
    let caption = gpui::point(card.center().x, card.bottom() - px(12.));
    cx.simulate_click(caption, gpui::Modifiers::default());
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.library.page.as_ref().unwrap().selected,
            Some(second.id)
        );
    });

    // A narrow window shows the item picked in the list's place.
    cx.simulate_resize(size(px(640.), px(800.)));
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    let back = cx.debug_bounds("library-back").unwrap();
    assert!(cx.debug_bounds("library-show-chat").is_some());
    cx.simulate_click(back.center(), gpui::Modifiers::default());
    cx.simulate_resize(size(px(1400.), px(800.)));
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    // A tab narrows at once; its items follow.
    let tab = cx.debug_bounds("library-tab-link").unwrap();
    cx.simulate_click(tab.center(), gpui::Modifiers::default());
    view.read_with(cx, |view, _| {
        let page = view.library.page.as_ref().unwrap();
        assert_eq!(page.filter.kind, Some(Kind::Link));
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        let page = view.library.page.as_ref().unwrap();
        assert!(!page.items().is_empty());
        assert!(page.items().iter().all(|item| item.kind == Kind::Link));
    });

    // Fetching shows before the file is here.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.act_on_library_item(&second, Act::Copy, window, cx);
            assert_eq!(view.library.fetching, Some((second.id, Act::Copy)));
        });
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.library.fetching.is_none());
    });

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.ask_to_purge_library(window, cx));
    });
    view.update(cx, |view, cx| {
        assert_eq!(view.menu.page, Some(MenuPage::PurgeLibrary));
        // Nothing can be confirmed before it was counted.
        assert!(view.menu.library_purge.as_ref().unwrap().total().is_none());
        view.count_library_purge(AGES[0], cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let total = view.menu.library_purge.as_ref().unwrap().total().unwrap();
            assert_eq!(total.files, 0, "everything in the sample is recent");
            view.confirm_library_purge(window, cx);
            assert_eq!(view.menu.page, Some(MenuPage::PurgeLibrary));
        });
    });
    assert!(Library::open(&path).unwrap().stored().unwrap().files > 0);
}

#[test]
fn only_the_machines_that_were_counted_are_purged() {
    let remote = |label: &str| {
        let target = sheprd_client::ConnectTarget::Ssh {
            target: label.to_owned(),
            session: String::new(),
        };
        service::Remote {
            host: crate::teleport::Host::new(&target).unwrap(),
            label: label.to_owned(),
            route: format!("ssh:{label}"),
        }
    };
    let purge = |counted| super::Purge {
        days: 30,
        before: 1,
        counted,
        // Two machines may have the same name.
        asked: vec![remote("studio"), remote("studio"), remote("away")],
        _count: None,
    };
    let answer = |label: &str| {
        (
            Some(label.to_owned()),
            Ok(sheprd_library::Purged::default()),
        )
    };
    let silent = |label: &str| (Some(label.to_owned()), Err(super::Error::WorkerStopped));
    let counted = purge(Some(vec![
        (None, Ok(sheprd_library::Purged::default())),
        silent("studio"),
        answer("studio"),
        silent("away"),
    ]));
    let (local, remotes) = counted.counted_on();
    assert!(local);
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].label, "studio");
    let (local, remotes) = purge(None).counted_on();
    assert!(!local && remotes.is_empty());
}

#[gpui::test]
fn a_chat_is_looked_for_here_only_when_it_ran_here(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = library(dir.path());
    let service = service::Service::new(path.clone());
    service.set_here("here");
    cx.update(|cx| cx.set_global(service));
    let mut item = loaded(&path).listing.items.remove(0);
    item.source.pane = Some("core:t1".into());
    let (view, cx) = cx.add_window_view(fixture_window);
    view.read_with(cx, |view, cx| {
        assert!(view.library_chat(&item, cx).is_some());
        // Forwarded by another computer, with a pane named like one here.
        item.host.id = "elsewhere".into();
        assert!(view.library_chat(&item, cx).is_none());
    });
}

#[test]
fn a_machine_reached_later_gets_a_route_though_no_item_changes() {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let a = Library::open(&library(dirs[0].path())).unwrap();
    let open = |index: usize| Library::open(&dirs[index].path().join("l/library.sqlite3")).unwrap();
    let (mut b, mut mine) = (open(1), open(2));
    let page = |from: &Library, host: &str| {
        let mut page = from.export(None, 0).unwrap();
        page.host = Some(Host {
            id: host.into(),
            label: host.into(),
        });
        page
    };
    b.import("ssh:a", page(&a, "a")).unwrap();
    mine.import("ssh:b", page(&b, "b")).unwrap();
    let (sequence, routes) = Default::default();
    service::publish(&mine, &sequence, &routes).unwrap();
    let before = sequence.load(std::sync::atomic::Ordering::Acquire);
    assert_eq!(routes.lock().unwrap().len(), 1);
    mine.import("ssh:a", page(&a, "a")).unwrap();
    service::publish(&mine, &sequence, &routes).unwrap();
    assert_eq!(sequence.load(std::sync::atomic::Ordering::Acquire), before);
    assert!(
        routes
            .lock()
            .unwrap()
            .contains(&("ssh:a".into(), "a".into()))
    );
}

mod viewer;
