use super::*;

fn pull(to: &mut Library, route: &str, from: &Library) {
    let more = sync::pull(to, route, 20, |replica, after| {
        let mut page = from.export(replica, after)?;
        page.host = Some(host(route));
        sync::encode(&page)
    })
    .unwrap();
    assert!(!more);
}

#[test]
fn items_thumbnails_and_purges_travel_through_a_third_computer() {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let [mut a, mut b, mut c] = [0, 1, 2].map(|index| open(dirs[index].path()));
    let picture = png(64);
    let id = a
        .record(
            &host("a"),
            new(Kind::Media, 10, Content::Bytes(picture.clone())),
        )
        .unwrap();
    pull(&mut b, "a", &a);
    pull(&mut c, "b", &b);
    let here = |library: &Library| library.listing(&Filter::default(), 9).unwrap().here;
    assert_eq!((here(&a), here(&c)), (Some(host("a")), None));
    let item = c.get(id).unwrap().unwrap();
    assert_eq!(c.routes_to("b-id").unwrap(), ["b"]);
    assert!(c.routes_to(&item.host.id).unwrap().is_empty());
    assert_eq!(item.host, host("a"));
    assert!(item.kept && c.thumb(id).unwrap().is_some());
    assert!(matches!(c.file(id), Err(Error::OnHost { host }) if host == "a"));

    // Only what the item's own computer said it is may be kept for it.
    assert!(matches!(c.add_copy(id, b"else"), Err(Error::InvalidItem)));
    c.add_copy(id, &picture).unwrap();
    assert!(c.file(id).is_ok());

    a.purge(11).unwrap();
    pull(&mut b, "a", &a);
    assert!(!b.get(id).unwrap().unwrap().kept);
    // A cycle ends: nothing older comes back, and nothing changes again.
    let settled = b.sequence().unwrap();
    pull(&mut b, "c", &c);
    pull(&mut b, "a", &a);
    assert!(!b.get(id).unwrap().unwrap().kept);
    assert_eq!(b.sequence().unwrap(), settled);
    pull(&mut a, "b", &b);
    assert!(a.get(id).unwrap().unwrap().host == host("a"));
}

#[test]
fn many_items_take_several_pages_and_a_rebuilt_library_starts_over() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut a = open(from.path());
    let mut b = open(to.path());
    for number in 0..150 {
        let url = format!("https://example.com/{number}");
        a.record(&host("a"), link(&url, "t", number)).unwrap();
    }
    assert!(a.export(None, 0).unwrap().more);
    pull(&mut b, "a", &a);
    assert_eq!(b.counts(&Filter::default()).unwrap().link, 150);

    let again = tempfile::tempdir().unwrap();
    let mut rebuilt = open(again.path());
    rebuilt
        .record(&host("a"), link("https://example.com/new", "t", 900))
        .unwrap();
    pull(&mut b, "a", &rebuilt);
    assert_eq!(b.counts(&Filter::default()).unwrap().link, 151);
}

#[test]
fn items_that_name_paths_or_odd_addresses_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = open(dir.path());
    a.record(&host("a"), link("https://example.com/", "t", 1))
        .unwrap();
    a.record(&host("a"), link("https://example.com/two", "t", 2))
        .unwrap();
    let page = a.export(None, 0).unwrap();
    let left = |page: &sync::Page| sync::decode(&sync::encode(page).unwrap()).unwrap().items;
    assert_eq!(left(&page).len(), 2);
    let spoiled = |spoil: fn(&mut crate::Item)| {
        let mut page = page.clone();
        spoil(&mut page.items[0].item);
        let items = left(&page);
        // What comes with it still arrives.
        assert_eq!(items.len(), 1);
        assert_eq!(items[0], page.items[1]);
    };
    spoiled(|item| item.name = Some("../../.bashrc".into()));
    spoiled(|item| item.sha = Some("../copy".into()));
    spoiled(|item| item.url = Some("file:///etc/passwd".into()));
    spoiled(|item| item.title = Some("x".repeat(5000)));
    let newer = String::from_utf8(sync::encode(&page).unwrap()).unwrap();
    let newer = newer.replacen("\"kind\":\"link\"", "\"kind\":\"hologram\"", 1);
    assert_eq!(sync::decode(newer.as_bytes()).unwrap().items.len(), 1);
    assert!(sync::decode(&vec![b' '; sync::MAX_BYTES + 1]).is_err());
}

#[test]
fn a_name_with_a_backslash_reaches_other_computers() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut a, mut b) = (open(from.path()), open(to.path()));
    let mut file = new(Kind::File, 1, Content::Bytes(b"x".to_vec()));
    file.name = Some("a\\b.txt".into());
    let id = a.record(&host("a"), file).unwrap();
    pull(&mut b, "a", &a);
    assert_eq!(b.get(id).unwrap().unwrap().name.as_deref(), Some("a-b.txt"));
}

#[test]
fn a_library_made_again_is_still_the_newer_one() {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let [mut a, mut b, mut again] = [0, 1, 2].map(|index| open(dirs[index].path()));
    let page = |at| new(Kind::Mockup, at, Content::Bytes(b"<p>".to_vec()));
    for at in 1..20 {
        a.record(&host("a"), link("https://example.com/", "t", at))
            .unwrap();
    }
    let id = a.record(&host("a"), page(30)).unwrap();
    a.purge(31).unwrap();
    pull(&mut b, "a", &a);
    assert!(!b.get(id).unwrap().unwrap().kept);
    std::thread::sleep(std::time::Duration::from_millis(5));
    again.record(&host("a"), page(40)).unwrap();
    pull(&mut b, "a", &again);
    assert!(b.get(id).unwrap().unwrap().kept);
}

#[test]
fn a_page_shown_once_gets_a_preview_that_travels() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut a = open(from.path());
    let mut b = open(to.path());
    let html = b"<h1>Merge now</h1>".to_vec();
    let page = a
        .record(
            &host("a"),
            new(Kind::Mockup, 10, Content::Bytes(html.clone())),
        )
        .unwrap();
    let mut elsewhere = new(Kind::Mockup, 11, Content::Bytes(b"<p>other</p>".to_vec()));
    elsewhere.source.session = "another".into();
    let other = a.record(&host("a"), elsewhere).unwrap();
    pull(&mut b, "a", &a);
    assert!(!b.get(page).unwrap().unwrap().has_thumb);

    assert!(a.page_unshown(&html).unwrap());
    assert!(!a.page_unshown(b"<h1>Unknown</h1>").unwrap());
    assert_eq!(a.show_page(b"<h1>Unknown</h1>", &png(64)).unwrap(), 0);
    assert_eq!(a.show_page(&html, b"not a picture").unwrap(), 0);
    let before = a.sequence().unwrap();
    assert_eq!(a.show_page(&html, &png(64)).unwrap(), 1);
    assert!(a.sequence().unwrap() > before, "watchers see the change");
    assert!(a.get(page).unwrap().unwrap().has_thumb);
    assert!(a.thumb(page).unwrap().is_some());
    assert!(!a.get(other).unwrap().unwrap().has_thumb, "only that page");
    assert_eq!(a.show_page(&html, &png(64)).unwrap(), 0, "kept once");
    assert!(!a.page_unshown(&html).unwrap());

    pull(&mut b, "a", &a);
    assert!(b.get(page).unwrap().unwrap().has_thumb);
    assert!(b.thumb(page).unwrap().is_some());
}

#[test]
fn a_page_preview_is_its_top_left_corner() {
    let preview = |width, height| {
        let mut page = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(width, height)
            .write_to(&mut page, image::ImageFormat::Png)
            .unwrap();
        let jpeg = crate::thumb::of_page(page.get_ref()).unwrap();
        let preview = image::load_from_memory(&jpeg).unwrap();
        (preview.width(), preview.height())
    };
    assert_eq!(preview(400, 2000), (400, 300), "a tall page's top");
    assert_eq!(preview(480, 120), (160, 120), "a wide page's start");
    assert_eq!(preview(400, 300), (400, 300));
}

#[test]
fn a_preview_taken_on_another_computer_reaches_the_owner_and_its_peers() {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let [mut a, mut b, mut c] = [0, 1, 2].map(|index| open(dirs[index].path()));
    let html = b"<h1>Shown on b</h1>".to_vec();
    let page = a
        .record(
            &host("a"),
            new(Kind::Mockup, 10, Content::Bytes(html.clone())),
        )
        .unwrap();
    pull(&mut b, "a", &a);
    pull(&mut c, "a", &a);
    let version = a.get(page).unwrap().unwrap().version;

    assert_eq!(b.show_page(&html, &png(64)).unwrap(), 1);
    assert_eq!(
        b.get(page).unwrap().unwrap().version,
        version,
        "a's to change"
    );
    pull(&mut a, "b", &b);
    pull(&mut c, "b", &b);
    for library in [&a, &c] {
        assert!(library.get(page).unwrap().unwrap().has_thumb);
        assert!(library.thumb(page).unwrap().is_some());
    }
    assert_eq!(a.get(page).unwrap().unwrap().version, version);

    // Once filled, the same preview changes nothing again.
    let settled = a.sequence().unwrap();
    pull(&mut a, "b", &b);
    pull(&mut a, "c", &c);
    assert_eq!(a.sequence().unwrap(), settled);
}

#[test]
fn a_links_social_card_previews_every_link_to_it_and_travels() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut a = open(from.path());
    let mut b = open(to.path());
    let url = "https://example.com/post";
    let here = a.record(&host("a"), link(url, "t", 10)).unwrap();
    let there = a.record(&host("a"), link(url, "u", 11)).unwrap();
    let other = a
        .record(&host("a"), link("https://example.org/", "t", 12))
        .unwrap();
    pull(&mut b, "a", &a);

    assert_eq!(a.show_link(url, b"not a picture").unwrap(), 0);
    assert_eq!(a.show_link(url, &png(64)).unwrap(), 2);
    assert_eq!(a.show_link(url, &png(64)).unwrap(), 0, "kept once");
    for id in [here, there] {
        assert!(a.thumb(id).unwrap().is_some());
    }
    assert!(!a.get(other).unwrap().unwrap().has_thumb);
    pull(&mut b, "a", &a);
    assert!(b.thumb(here).unwrap().is_some());
}
