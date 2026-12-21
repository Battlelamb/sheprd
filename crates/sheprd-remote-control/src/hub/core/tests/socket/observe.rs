//! A phone's emulator watches a Herdr 2 terminal through an attach of its
//! own: it paints first, carries the history asked for, and never drives.

use super::*;

#[test]
fn watching_as_bytes_paints_first_and_never_sizes_the_terminal() {
    let (source, fake) = fake();
    source.poll().unwrap();
    let attachment = source.observe(&id("t1"), 200).unwrap();
    let asked = fake.attaches.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(asked["observe"], true);
    assert_eq!(asked["history"], 200);
    assert_eq!(asked["terminal"], "t1");
    assert_eq!((&asked["cols"], &asked["rows"]), (&json!(80), &json!(24)));
    assert_eq!(
        (attachment.terminal.cols, attachment.terminal.rows),
        (80, 24)
    );
    let paint = attachment.read(Duration::from_secs(2)).unwrap();
    assert_eq!(paint.bytes, b"\x1b[31mhello\x1b[0m\x1b[?2004h");
    assert!(fake.resizes.try_recv().is_err(), "watching sizes nothing");
    assert!(source.observe(&id("t404"), 200).is_err());
    drop(attachment);
    drop(source);
    fake.server.join().unwrap();
}

#[tokio::test]
async fn only_a_herdr_2_pane_is_watched_as_bytes() {
    let hub = Hub::offline(Layout::default());
    assert!(matches!(
        hub.observe_terminal("p2", 200).await,
        Err(crate::hub::Error::Response)
    ));
}
