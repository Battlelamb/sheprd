use super::*;

fn base() -> Url {
    Url::parse("https://example.com/posts/1").unwrap()
}

#[test]
fn a_page_names_its_card_in_its_head() {
    let html = r#"<!doctype html><html><head>
        <meta charset="utf-8">
        <META property="og:title" content="A post">
        <meta property='og:image' content='/cards/1.png?a=1&amp;b=2'>
        <meta name=twitter:image content=https://cdn.example.com/t.jpg>
        </head><body><meta property="og:image" content="https://evil.example/x.png"></body>"#;
    assert_eq!(
        card(html, &base()).unwrap().as_str(),
        "https://example.com/cards/1.png?a=1&b=2"
    );
    let twitter =
        r#"<head><meta name="twitter:image" content="https://cdn.example.com/t.jpg"/></head>"#;
    assert_eq!(
        card(twitter, &base()).unwrap().as_str(),
        "https://cdn.example.com/t.jpg"
    );
}

#[test]
fn a_page_without_a_card_or_with_another_scheme_has_none() {
    for html in [
        "<head><title>Plain</title></head>",
        "<head><meta property=\"og:image\" content=\"javascript:alert(1)\"></head>",
        "<head><meta property=\"og:image\" content=\"file:///etc/passwd\"></head>",
        "<head><meta property=\"og:image\" content=\"https://user:pw@example.com/a.png\"></head>",
        "<head><meta property=\"og:image\"></head>",
        "<head><metadata property=\"og:image\" content=\"/a.png\"></head>",
        "",
    ] {
        assert_eq!(card(html, &base()), None, "{html}");
    }
}

#[test]
fn only_public_addresses_are_asked() {
    for private in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "255.255.255.255",
        "224.0.0.1",
        "192.0.0.8",
        "198.18.0.1",
        "::1",
        "::",
        "fe80::1",
        "fc00::1",
        "fd12:3456::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "64:ff9b::a00:1",
        "2001:db8::1",
        "ff02::1",
    ] {
        assert!(!public_ip(private.parse().unwrap()), "{private}");
    }
    for public in [
        "93.184.216.34",
        "1.1.1.1",
        "2606:4700::1111",
        "::ffff:8.8.8.8",
    ] {
        assert!(public_ip(public.parse().unwrap()), "{public}");
    }
}

#[test]
fn a_link_to_this_computer_is_never_asked() {
    for url in [
        "http://127.0.0.1:9/",
        "http://localhost:9/",
        "http://[::1]:9/",
    ] {
        assert!(
            matches!(fetch(url), Err(Error::Fetch(error)) if matches!(*error, ureq::Error::HostNotFound)),
            "{url}"
        );
    }
    assert!(matches!(fetch("ftp://example.com/"), Err(Error::NotWeb)));
}
