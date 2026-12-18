use super::*;
use crate::cli::control::MachineCommand;
use base64::Engine as _;
use image::{ImageBuffer, Rgb, RgbImage};
use std::path::PathBuf;

/// A handler with the MCP server on and the machine switch as given, whose
/// screenshot command writes `screen` as a PNG where it is told to.
fn handler(machines: bool, screen: RgbImage) -> (impl Handler, Rc<RefCell<Vec<PathBuf>>>) {
    let paths = Rc::<RefCell<Vec<PathBuf>>>::default();
    let seen = Rc::clone(&paths);
    let handler = Sheprd::new(
        move || Switches {
            mcp: true,
            machines,
        },
        move |command: ControlCommand, _: &Context| {
            let ControlCommand::Machine(MachineCommand::Screenshot { path, .. }) = command else {
                return Ok(Output::message("listed"));
            };
            screen
                .save_with_format(&path, image::ImageFormat::Png)
                .unwrap();
            seen.borrow_mut().push(path.clone());
            Output::data("Saved", &json!({ "path": path }))
        },
    );
    (handler, paths)
}

/// A picture whose JPEG does not shrink much: every pixel differs.
fn noise(width: u32, height: u32) -> RgbImage {
    let mut state = 0x9e37_79b9_u32;
    ImageBuffer::from_fn(width, height, |_, _| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [r, g, b, _] = state.to_le_bytes();
        Rgb([r, g, b])
    })
}

fn names(handler: &mut impl Handler) -> Vec<String> {
    handler.tools().into_iter().map(|tool| tool.name).collect()
}

#[test]
fn machine_tools_need_their_own_switch_in_the_list_and_the_call() {
    let (mut off, paths) = handler(false, noise(8, 8));
    assert!(
        names(&mut off)
            .iter()
            .all(|name| !name.starts_with("machine_"))
    );
    assert!(names(&mut off).contains(&"status".to_owned()));
    let refused = off
        .call(call("machine_screenshot", json!({ "name": "dev" })))
        .unwrap();
    assert!(refused.is_error);
    assert!(text(&refused).contains("virtual machine tools are off"));
    assert!(paths.borrow().is_empty());

    let (mut on, _) = handler(true, noise(8, 8));
    let listed = names(&mut on);
    for name in ["machine_agent", "machine_list", "machine_screenshot"] {
        assert!(listed.contains(&name.to_owned()), "{name}");
    }
}

#[test]
fn machine_tools_say_what_they_do_and_default_to_the_default_machine() {
    let effect = |name| tools::find(name).unwrap().effect;
    for name in [
        "machine_agent",
        "machine_list",
        "machine_screenshot",
        "machine_wait",
    ] {
        assert_eq!(effect(name), tools::Effect::Reads, "{name}");
    }
    for name in [
        "machine_claim",
        "machine_release",
        "machine_click",
        "machine_scroll",
        "machine_drag",
        "machine_move",
    ] {
        assert_eq!(effect(name), tools::Effect::Changes, "{name}");
    }
    // What can delete files or send messages inside the machine.
    for name in ["machine_type", "machine_key", "machine_exec"] {
        assert_eq!(effect(name), tools::Effect::Removes, "{name}");
    }
    assert_eq!(
        build("machine_agent", json!({})).unwrap(),
        ControlCommand::Machine(MachineCommand::Agent {
            name: "default".into()
        })
    );
    assert!(matches!(
        build("machine_screenshot", json!({ "name": "x".repeat(65) })),
        Err(Error::TooLong { name: "name", .. })
    ));
}

#[test]
fn a_screenshot_is_a_jpeg_image_with_its_click_scale_and_its_file_is_removed() {
    let (mut handler, paths) = handler(true, noise(2560, 1600));
    let result = handler
        .call(call("machine_screenshot", json!({ "name": "dev" })))
        .unwrap();
    assert!(!result.is_error, "{result:?}");
    let [
        sheprd_mcp::Content::Image { data, mime_type },
        sheprd_mcp::Content::Text { text },
    ] = &result.content[..]
    else {
        panic!("expected an image and a text, got {:?}", result.content);
    };
    assert_eq!(mime_type, "image/jpeg");
    let jpeg = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap();
    assert!(jpeg.len() <= picture::MAX_JPEG);
    let decoded = image::load_from_memory(&jpeg).unwrap();
    let data = structured(&result);
    assert_eq!(data["width"], decoded.width());
    assert_eq!(data["height"], decoded.height());
    assert!(decoded.width() <= picture::MAX_EDGE);
    assert_eq!(data["screen_width"], 2560);
    assert_eq!(data["screen_height"], 1600);
    let scale = data["click_scale"].as_f64().unwrap();
    assert!((scale * f64::from(decoded.width()) - 2560.0).abs() < 1e-6);
    assert!(text.contains("2560x1600"), "{text}");
    assert!(text.contains("directly to machine_click"), "{text}");
    assert!(!text.contains("multiply"), "{text}");
    // The private file the app wrote is gone once the call answered.
    let written = paths.borrow();
    assert_eq!(written.len(), 1);
    assert!(written[0].is_absolute());
    assert!(!written[0].exists());
    // The whole answer still fits one message.
    assert!(serde_json::to_vec(&result).unwrap().len() < sheprd_mcp::MAX_MESSAGE - 1024);
}

#[test]
fn a_screen_that_compresses_keeps_its_size_up_to_the_edge() {
    // Smooth like a desktop, unlike `noise`, which only fits small.
    let gradient = |width, height| {
        image::DynamicImage::ImageRgb8(ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        }))
    };
    let small = picture::fit(&gradient(640, 400)).unwrap();
    assert_eq!((small.width, small.height), (640, 400));
    let large = picture::fit(&gradient(2880, 1800)).unwrap();
    assert_eq!((large.width, large.height), (picture::MAX_EDGE, 800));
}

#[test]
fn a_failed_screenshot_is_the_apps_error_and_leaves_no_file() {
    let paths = Rc::<RefCell<Vec<PathBuf>>>::default();
    let seen = Rc::clone(&paths);
    let mut handler = Sheprd::new(
        || Switches {
            mcp: true,
            machines: true,
        },
        move |command: ControlCommand, _: &Context| {
            if let ControlCommand::Machine(MachineCommand::Screenshot { path, .. }) = command {
                seen.borrow_mut().push(path);
            }
            Err(crate::Error::from(Error::MachinesOff))
        },
    );
    let result = handler.call(call("machine_screenshot", json!({}))).unwrap();
    assert!(result.is_error);
    assert!(!paths.borrow()[0].exists());
}

/// Patches width and height in a PNG's IHDR chunk and updates its CRC so the
/// decoder reaches the dimension and allocation limit checks without failing
/// checksum verification first.
fn png_claiming(mut png: Vec<u8>, width: u32, height: u32) -> Vec<u8> {
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&png[12..29]);
    png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    png
}

#[test]
fn a_screenshot_claiming_a_huge_size_is_refused_before_allocating() {
    let mut rgb = Vec::new();
    image::DynamicImage::ImageRgb8(RgbImage::new(8, 8))
        .write_to(&mut io::Cursor::new(&mut rgb), image::ImageFormat::Png)
        .unwrap();
    let mut gray = Vec::new();
    image::DynamicImage::ImageLuma8(image::GrayImage::new(8, 8))
        .write_to(&mut io::Cursor::new(&mut gray), image::ImageFormat::Png)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (label, base) in [("rgb", rgb), ("gray", gray)] {
        for (width, height) in [
            (60_000_u32, 60_000_u32),
            (8_193, 1),
            (1, 8_193),
            // 8192x8192 gray would decode to 64 MiB but expand to 256 MiB RGBA.
            (8_192, 8_192),
        ] {
            let path = dir.path().join(format!("{label}-{width}x{height}.png"));
            std::fs::write(&path, png_claiming(base.clone(), width, height)).unwrap();
            let err = picture::answer("dev", &path).unwrap_err();
            assert!(
                matches!(err, Error::Decode(image::ImageError::Limits(_))),
                "{label} {width}x{height}: expected Limits error, got {err:?}"
            );
        }
    }
    // Non-PNG bytes (even a valid JPEG) are refused because screenshots are always PNG.
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode_image(&RgbImage::new(8, 8))
        .unwrap();
    let fake = dir.path().join("fake.png");
    std::fs::write(&fake, jpeg).unwrap();
    assert!(matches!(
        picture::answer("dev", &fake),
        Err(Error::Decode(_))
    ));
}
