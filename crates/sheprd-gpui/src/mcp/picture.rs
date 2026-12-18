//! `machine_screenshot`'s picture: the PNG `sheprd machine screenshot`
//! writes, turned into a JPEG small enough for one MCP message, which the
//! client's model sees as an image. All of it runs in the `sheprd mcp`
//! process, never in the app.

use super::Error;
use crate::cli::control::{ControlCommand, MachineCommand};
use base64::Engine as _;
use image::{DynamicImage, imageops::FilterType};
use serde_json::json;
use sheprd_mcp::{Content, ToolResult};
use std::path::Path;
use tempfile::TempPath;

/// The longest edge of the picture sent: models see a screen of about this
/// size best, and a larger one rarely fits [`MAX_JPEG`].
pub(super) const MAX_EDGE: u32 = 1280;
/// The smallest longest edge worth sending; below it text is unreadable.
const MIN_EDGE: u32 = 480;
/// JPEG qualities tried in turn at each size.
const QUALITIES: [u8; 3] = [80, 65, 50];
/// The most JPEG bytes one answer carries: base64 adds a third, and the
/// text and data around it need a few KiB.
pub(super) const MAX_JPEG: usize = (sheprd_mcp::MAX_MESSAGE - 16 * 1024) / 4 * 3;

/// Gives a screenshot command a new private file to write, kept until the
/// returned path drops; `None` for any other command.
pub(super) fn prepare(command: &mut ControlCommand) -> Result<Option<TempPath>, Error> {
    let ControlCommand::Machine(MachineCommand::Screenshot { path, .. }) = command else {
        return Ok(None);
    };
    // Made with O_EXCL in the user's temporary folder, so nothing another
    // user placed there is written through.
    let file = tempfile::Builder::new()
        .prefix("sheprd-mcp-")
        .suffix(".png")
        .tempfile()
        .map_err(Error::Picture)?
        .into_temp_path();
    path.clone_from(&file.to_path_buf());
    Ok(Some(file))
}

/// The answer for machine `name`'s screenshot written at `png`.
pub(super) fn answer(name: &str, png: &Path) -> Result<ToolResult, Error> {
    let screen = image::ImageReader::open(png)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(Error::Picture)?
        .decode()
        .map_err(Error::Decode)?;
    let picture = fit(&screen)?;
    let click_scale = f64::from(screen.width()) / f64::from(picture.width);
    let text = format!(
        "Screen of {name}: a {}x{} JPEG of its {}x{} screen. To click a point in this picture, multiply its x and y by {click_scale:.3}.", // i18n: data
        picture.width,
        picture.height,
        screen.width(),
        screen.height(),
    );
    let data = json!({
        "name": name,
        "width": picture.width,
        "height": picture.height,
        "screen_width": screen.width(),
        "screen_height": screen.height(),
        "click_scale": click_scale,
    });
    let serde_json::Value::Object(data) = data else {
        unreachable!("json! of an object is an object");
    };
    Ok(ToolResult {
        content: vec![
            Content::Image {
                data: base64::engine::general_purpose::STANDARD.encode(&picture.jpeg),
                mime_type: "image/jpeg".into(),
            },
            Content::Text { text },
        ],
        structured_content: Some(data),
        is_error: false,
    })
}

pub(super) struct Picture {
    pub(super) jpeg: Vec<u8>,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// The largest JPEG of `screen`, at most [`MAX_EDGE`] on its longest edge,
/// that fits [`MAX_JPEG`]: lower quality first, then a quarter smaller.
pub(super) fn fit(screen: &DynamicImage) -> Result<Picture, Error> {
    let longest = screen.width().max(screen.height()).max(1);
    let mut edge = longest.min(MAX_EDGE);
    loop {
        let scaled = if edge == longest {
            screen.to_rgb8()
        } else {
            // `resize` keeps the aspect ratio within edge x edge.
            screen.resize(edge, edge, FilterType::Triangle).to_rgb8()
        };
        for quality in QUALITIES {
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality)
                .encode_image(&scaled)
                .map_err(Error::Decode)?;
            if jpeg.len() <= MAX_JPEG {
                return Ok(Picture {
                    jpeg,
                    width: scaled.width(),
                    height: scaled.height(),
                });
            }
        }
        if edge <= MIN_EDGE {
            return Err(Error::PictureTooLarge);
        }
        edge = (edge * 3 / 4).max(MIN_EDGE);
    }
}
