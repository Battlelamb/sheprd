#![allow(clippy::expect_used, clippy::unwrap_used)]
use super::wire::*;
use super::*;
use std::io::{self, Cursor, Read, Write};

/// A stream that hands back `reply` and keeps what was written.
struct Peer {
    reply: Cursor<Vec<u8>>,
    sent: Vec<u8>,
}

impl Read for Peer {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.reply.read(buffer)
    }
}

impl Write for Peer {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.sent.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn framed(body: &[u8]) -> Vec<u8> {
    let mut framed = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    framed.extend_from_slice(body);
    framed
}

#[test]
fn a_request_is_framed_json_and_its_reply_is_read_whole() {
    let mut peer = Peer {
        reply: Cursor::new(framed(br#"{"ok":true}"#)),
        sent: Vec::new(),
    };
    let request = Request::Type { text: "hi".into() };
    let reply = exchange(&mut peer, &request).unwrap();
    assert_eq!(reply, br#"{"ok":true}"#);
    let length = u32::from_be_bytes(peer.sent[..4].try_into().unwrap()) as usize;
    assert_eq!(length, peer.sent.len() - 4);
    let sent: serde_json::Value = serde_json::from_slice(&peer.sent[4..]).unwrap();
    assert_eq!(sent, serde_json::json!({"op": "type", "text": "hi"}));
}

#[test]
fn exchange_with_auth_attaches_token_field() {
    let mut peer = Peer {
        reply: Cursor::new(framed(br#"{"ok":true}"#)),
        sent: Vec::new(),
    };
    let request = Request::Hello;
    let reply = exchange_with_auth(&mut peer, &request, Some("secret-token-value")).unwrap();
    assert_eq!(reply, br#"{"ok":true}"#);
    let sent: serde_json::Value = serde_json::from_slice(&peer.sent[4..]).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"op": "hello", "auth": "secret-token-value"})
    );
}

#[test]
fn requests_are_spelled_as_the_agent_reads_them() {
    use sheprd_control_protocol::protocol::tabs::{MachineButton, MachineModifier};
    let cases = [
        (Request::Hello, serde_json::json!({"op": "hello"})),
        (
            Request::Exec {
                argv: vec!["ls".into()],
                cwd: None,
                timeout_ms: 1000,
            },
            serde_json::json!({"op": "exec", "argv": ["ls"], "timeout_ms": 1000}),
        ),
        (
            Request::Click {
                x: 1,
                y: 2,
                button: MachineButton::Right,
                count: 2,
            },
            serde_json::json!({"op": "click", "x": 1, "y": 2, "button": "right", "count": 2}),
        ),
        (
            Request::Key {
                key: "q".into(),
                modifiers: vec![MachineModifier::Cmd, MachineModifier::Option],
            },
            serde_json::json!({"op": "key", "key": "q", "modifiers": ["cmd", "option"]}),
        ),
    ];
    for (request, wire) in cases {
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
    }
}

#[test]
fn a_reply_past_the_limit_is_refused_before_it_is_read() {
    let prefix = u32::try_from(MAX_REPLY + 1).unwrap().to_be_bytes();
    let error = read_reply(Cursor::new(prefix.to_vec())).unwrap_err();
    assert!(matches!(error, Error::TooLarge(_)), "{error:?}");
}

#[test]
fn a_cut_reply_is_lost_not_parsed() {
    let mut cut = framed(br#"{"ok":true}"#);
    cut.truncate(8);
    let error = read_reply(Cursor::new(cut)).unwrap_err();
    assert!(matches!(error, Error::Io(_)), "{error:?}");
}

#[test]
fn a_refusal_says_why() {
    let body = br#"{"ok":false,"error":"accessibility","message":"allow it"}"#;
    let error = parse::<Done>(body).unwrap_err();
    assert!(
        matches!(
            &error,
            Error::Refused {
                refusal: Refusal::Accessibility,
                message,
            } if message == "allow it"
        ),
        "{error:?}"
    );
}

#[test]
fn an_unknown_refusal_is_unreadable() {
    let error = parse::<Done>(br#"{"ok":false,"error":"tired"}"#).unwrap_err();
    assert!(matches!(error, Error::Reply(_)), "{error:?}");
}

#[test]
fn a_command_that_a_signal_ended_has_no_status() {
    let body = br#"{"ok":true,"stdout":"","stderr":"","truncated":false,"timed_out":true}"#;
    let exec: Exec = parse(body).unwrap();
    assert_eq!(exec.status, None);
    assert!(exec.timed_out);
}

#[test]
fn hello_reads_the_screen_and_permissions() {
    let body = br#"{"ok":true,"version":1,"width":2560,"height":1600,"scale":2,
        "accessibility":true,"screen_recording":false}"#;
    let hello: Hello = parse(body).unwrap();
    assert_eq!((hello.width, hello.height), (2560, 1600));
    assert!(hello.accessibility && !hello.screen_recording);
}

#[test]
fn output_keeps_its_end_and_whole_characters() {
    assert_eq!(tail("short".into(), 10), ("short".into(), false));
    assert_eq!(tail("abcdef".into(), 3), ("def".into(), true));
    // "é" is two bytes: a cut through it moves past it.
    assert_eq!(tail("aéb".into(), 2), ("b".into(), true));
}

#[test]
fn a_png_header_gives_its_size() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend_from_slice(&2528_u32.to_be_bytes());
    png.extend_from_slice(&1706_u32.to_be_bytes());
    png.extend_from_slice(b"rest of the image");
    assert_eq!(png_size(&png), Some((2528, 1706)));
}

#[test]
fn bytes_that_are_not_a_png_have_no_size() {
    // The guest is not trusted with what lands at the caller's path.
    assert_eq!(png_size(b"#!/bin/sh\nrm -rf ~\n and some more bytes"), None);
    assert_eq!(png_size(b"\x89PNG\r\n\x1a\n"), None);
    let mut wrong_chunk = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIDAT".to_vec();
    wrong_chunk.extend_from_slice(&[0; 8]);
    assert_eq!(png_size(&wrong_chunk), None);
}

mod capabilities;
mod waits;

#[test]
fn parse_frame_reply_rejects_oversized_jpeg_dimensions() {
    use image::{RgbImage, codecs::jpeg::JpegEncoder};

    let mut base = Vec::new();
    JpegEncoder::new_with_quality(&mut base, 50)
        .encode_image(&RgbImage::new(320, 200))
        .expect("encode base jpeg");
    let sof_pos = base
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .expect("SOF0 marker");

    // Valid reply within bounds succeeds.
    let ok_json = serde_json::json!({
        "ok": true,
        "hash": "abc123",
        "width": 1280,
        "height": 800,
        "jpeg": base64::engine::general_purpose::STANDARD.encode(&base),
    })
    .to_string();
    assert!(parse_frame_reply(ok_json.as_bytes()).is_ok());

    // Crafted 8000x8000 JPEG is rejected before decoding pixels.
    let mut bomb = base.clone();
    bomb[sof_pos + 5..sof_pos + 7].copy_from_slice(&8000u16.to_be_bytes());
    bomb[sof_pos + 7..sof_pos + 9].copy_from_slice(&8000u16.to_be_bytes());
    let bomb_json = serde_json::json!({
        "ok": true,
        "hash": "bomb1",
        "width": 16000,
        "height": 16000,
        "jpeg": base64::engine::general_purpose::STANDARD.encode(&bomb),
    })
    .to_string();
    assert!(matches!(
        parse_frame_reply(bomb_json.as_bytes()),
        Err(Error::NotPng)
    ));
}

fn screenshot_reply() -> Vec<u8> {
    let mut png = Cursor::new(Vec::new());
    image::RgbImage::new(80, 50)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    serde_json::to_vec(&serde_json::json!({
        "ok": true, "width": 80, "height": 50,
        "png": base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
    }))
    .unwrap()
}

/// Each reply can be used only once. An unexpected request fails the test.
fn capture(
    cx: &mut gpui::TestAppContext,
    name: &Name,
    since: Option<String>,
    mut frame: Option<&'static [u8]>,
    mut screenshot: Option<Vec<u8>>,
) -> Task<Result<Frame>> {
    cx.update(|cx| {
        frame_with(
            name,
            Some(GuestOs::Linux),
            40,
            55,
            since,
            cx,
            move |_, request, _| {
                Task::ready(Ok(match request {
                    Request::Frame { .. } => {
                        frame.take().expect("unexpected frame request").to_vec()
                    }
                    Request::Screenshot => {
                        screenshot.take().expect("unexpected screenshot request")
                    }
                    _ => panic!("unexpected request"),
                }))
            },
        )
    })
}

#[gpui::test]
async fn grim_without_jpeg_uses_png_and_rechecks_later(cx: &mut gpui::TestAppContext) {
    let name = Name::try_from("no-jpeg".to_owned()).unwrap();
    let failed =
        br#"{"ok":false,"error":"failed","message":"frame capture failed: jpeg support disabled"}"#;
    let first = capture(cx, &name, None, Some(failed), Some(screenshot_reply()))
        .await
        .unwrap();
    assert_eq!((first.width, first.height), (80, 50));
    let jpeg =
        image::load_from_memory_with_format(first.jpeg.as_ref().unwrap(), image::ImageFormat::Jpeg)
            .unwrap();
    assert_eq!((jpeg.width(), jpeg.height()), (40, 25));

    let next = capture(
        cx,
        &name,
        Some(first.hash.clone()),
        None,
        Some(screenshot_reply()),
    )
    .await
    .unwrap();
    assert_eq!(next.hash, first.hash);
    assert!(next.jpeg.is_none());
    assert!(!use_screenshot(
        &name,
        Instant::now() + Duration::from_secs(61)
    ));
    reset_frame_capability(&name);
}

#[gpui::test]
async fn unknown_frame_op_uses_screenshots_until_restart(cx: &mut gpui::TestAppContext) {
    let name = Name::try_from("legacy".to_owned()).unwrap();
    let invalid = br#"{"ok":false,"error":"invalid","message":"unknown op"}"#;
    capture(cx, &name, None, Some(invalid), Some(screenshot_reply()))
        .await
        .unwrap();
    assert!(use_screenshot(
        &name,
        Instant::now() + Duration::from_secs(61)
    ));
    reset_frame_capability(&name);
    assert!(!use_screenshot(&name, Instant::now()));
}

#[gpui::test]
async fn unavailable_desktop_does_not_enable_fallback(cx: &mut gpui::TestAppContext) {
    let name = Name::try_from("booting".to_owned()).unwrap();
    let starting = br#"{"ok":false,"error":"not_ready"}"#;
    let error = capture(cx, &name, None, Some(starting), None)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        Error::Refused {
            refusal: Refusal::NotReady,
            ..
        }
    ));
    assert!(!use_screenshot(&name, Instant::now()));
}

#[gpui::test]
async fn invalid_screenshot_does_not_lock_the_viewer_into_png(cx: &mut gpui::TestAppContext) {
    let name = Name::try_from("bad-png".to_owned()).unwrap();
    let failed = br#"{"ok":false,"error":"failed"}"#;
    let bad_png = br#"{"ok":true,"width":80,"height":50,"png":"YWJj"}"#;
    let error = capture(cx, &name, None, Some(failed), Some(bad_png.to_vec()))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotPng));

    let unchanged = br#"{"ok":true,"hash":"same","width":80,"height":50}"#;
    let next = capture(cx, &name, Some("same".into()), Some(unchanged), None)
        .await
        .unwrap();
    assert_eq!(next.hash, "same");
    assert!(next.jpeg.is_none());
}

#[gpui::test]
async fn macos_guest_frame_failure_is_preserved(cx: &mut gpui::TestAppContext) {
    let name = Name::try_from("mac-guest".to_owned()).unwrap();
    let result = cx
        .update(|cx| {
            frame_with(
                &name,
                Some(GuestOs::Macos),
                40,
                55,
                None,
                cx,
                |_, request, _| {
                    assert!(matches!(request, Request::Frame { .. }));
                    Task::ready(Ok(br#"{"ok":false,"error":"failed"}"#.to_vec()))
                },
            )
        })
        .await;
    assert!(matches!(
        result,
        Err(Error::Refused {
            refusal: Refusal::Failed,
            ..
        })
    ));
}
