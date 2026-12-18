//! `machine_screenshot`'s picture: the PNG `sheprd machine screenshot`
//! writes, turned into a JPEG small enough for one MCP message, which the
//! client's model sees as an image. All of it runs in the `sheprd mcp`
//! process, never in the app.

use super::Error;
use crate::cli::control::{ControlCommand, MachineCommand};
use base64::Engine as _;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, Limits, imageops::FilterType};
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
/// The largest guest screen side accepted before allocating pixel buffers.
const MAX_SCREEN_SIDE: u32 = crate::machine::MAX_DISPLAY_SIDE as u32;
/// The most RGBA bytes a guest screenshot may expand to (fits an 8K 16:9
/// display while refusing oversized or grayscale-bomb PNGs up front).
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;

/// Gives a screenshot command a new private file to write, kept until the
/// returned path drops; `None` for any other command.
pub(super) fn prepare(command: &mut ControlCommand) -> Result<Option<TempPath>, Error> {
    let ControlCommand::Machine(machine) = command else {
        return Ok(None);
    };
    let inner = match machine {
        MachineCommand::On { command, .. } => command.as_mut(),
        other => other,
    };
    let MachineCommand::Screenshot { path, .. } = inner else {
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
    let screen = decode_png(png)?;
    let picture = fit(&screen)?;
    let click_scale = f64::from(screen.width()) / f64::from(picture.width);
    let text = format!(
        "Screen of {name}: a {}x{} JPEG of its {}x{} screen. Pass x and y from this picture directly to machine_click; it applies click_scale ({click_scale:.3}) automatically.", // i18n: data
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

/// Decodes the guest's screenshot PNG with strict dimension and allocation
/// limits, refusing oversized headers before any pixel buffer is allocated.
fn decode_png(png: &Path) -> Result<DynamicImage, Error> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SCREEN_SIDE);
    limits.max_image_height = Some(MAX_SCREEN_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    let mut reader = image::ImageReader::open(png).map_err(Error::Picture)?;
    reader.set_format(ImageFormat::Png);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(Error::Decode)?;
    let (width, height) = decoder.dimensions();
    let expanded = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    if width == 0
        || height == 0
        || width > MAX_SCREEN_SIDE
        || height > MAX_SCREEN_SIDE
        || expanded > MAX_DECODE_BYTES
    {
        return Err(Error::Decode(image::ImageError::Limits(
            image::error::LimitError::from_kind(image::error::LimitErrorKind::DimensionError),
        )));
    }
    DynamicImage::from_decoder(decoder).map_err(Error::Decode)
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
            resize_to_rgb8(screen, edge)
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

/// Resizes `screen` to fit within `max_edge` x `max_edge` while preserving
/// aspect ratio, avoiding a full-resolution RGBA copy for common RGB8/RGBA8
/// screenshots.
fn resize_to_rgb8(screen: &DynamicImage, max_edge: u32) -> image::RgbImage {
    let (width, height) = scaled_dimensions(screen.width(), screen.height(), max_edge);
    match screen {
        DynamicImage::ImageRgb8(rgb) => {
            image::imageops::resize(rgb, width, height, FilterType::Triangle)
        }
        DynamicImage::ImageRgba8(rgba) => DynamicImage::ImageRgba8(image::imageops::resize(
            rgba,
            width,
            height,
            FilterType::Triangle,
        ))
        .into_rgb8(),
        _ => screen
            .resize(max_edge, max_edge, FilterType::Triangle)
            .into_rgb8(),
    }
}

fn scaled_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_edge || longest == 0 {
        return (width.max(1), height.max(1));
    }
    let ratio = f64::from(max_edge) / f64::from(longest);
    let scaled_width = (f64::from(width) * ratio).round().max(1.0) as u32;
    let scaled_height = (f64::from(height) * ratio).round().max(1.0) as u32;
    (scaled_width.min(max_edge), scaled_height.min(max_edge))
}
