//! Converts raw guest PNG screenshots returned by `sheprd-machine-broker` into
//! bounded JPEG images that fit comfortably inside one MCP response message.

use base64::Engine as _;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, Limits, imageops::FilterType};
use serde_json::{Map, Value, json};
use sheprd_mcp::{Content, ToolResult};
use std::io::Cursor;

const MAX_EDGE: u32 = 1280;
const MIN_EDGE: u32 = 480;
const QUALITIES: [u8; 3] = [80, 65, 50];
/// Most JPEG bytes one MCP answer carries after base64 overhead and envelope.
pub(super) const MAX_JPEG: usize = (sheprd_mcp::MAX_MESSAGE - 16 * 1024) / 4 * 3;
/// Largest guest display side accepted before allocating pixel buffers.
const MAX_SCREEN_SIDE: u32 = 8192;
/// Most RGBA bytes a guest screenshot may expand to (8K 16:9 cap).
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;

pub(super) struct EncodedScreenshot {
    pub(super) result: ToolResult,
    pub(super) click_scale: f64,
}

/// Decodes a PNG returned by the guest agent, fits it into a bounded JPEG, and
/// produces an MCP [`ToolResult`] carrying the image plus coordinate scale data.
pub(super) fn encode_screenshot(name: &str, png_bytes: &[u8]) -> Result<EncodedScreenshot, String> {
    let screen = decode_png(png_bytes)?;
    let (jpeg, width, height) = fit(&screen)?;
    let click_scale = f64::from(screen.width()) / f64::from(width);
    let text = format!(
        "Screen of {name}: a {width}x{height} JPEG of its {}x{} screen. Pass x and y from this image directly to vm_click/vm_drag/vm_scroll/vm_move; click_scale ({click_scale:.3}) is applied automatically.",
        screen.width(),
        screen.height(),
    );
    let mut data = Map::new();
    data.insert("name".into(), json!(name));
    data.insert("width".into(), json!(width));
    data.insert("height".into(), json!(height));
    data.insert("screen_width".into(), json!(screen.width()));
    data.insert("screen_height".into(), json!(screen.height()));
    data.insert("click_scale".into(), json!(click_scale));

    let result = ToolResult {
        content: vec![
            Content::Image {
                data: base64::engine::general_purpose::STANDARD.encode(&jpeg),
                mime_type: "image/jpeg".into(),
            },
            Content::Text { text },
        ],
        structured_content: Some(data),
        is_error: false,
    };
    Ok(EncodedScreenshot {
        result,
        click_scale,
    })
}

fn decode_png(png_bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SCREEN_SIDE);
    limits.max_image_height = Some(MAX_SCREEN_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    let mut reader = image::ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|error| format!("invalid guest PNG screenshot: {error}"))?;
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
        return Err(format!(
            "guest screenshot dimensions {width}x{height} exceed safety limits"
        ));
    }
    DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("failed to decode guest PNG screenshot: {error}"))
}

fn fit(screen: &DynamicImage) -> Result<(Vec<u8>, u32, u32), String> {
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
                .map_err(|error| format!("failed to encode JPEG screenshot: {error}"))?;
            if jpeg.len() <= MAX_JPEG {
                return Ok((jpeg, scaled.width(), scaled.height()));
            }
        }
        if edge <= MIN_EDGE {
            return Err("screenshot too detailed to fit inside one MCP message".into());
        }
        edge = (edge * 3 / 4).max(MIN_EDGE);
    }
}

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

/// Scales a coordinate from the last screenshot's image space to guest pixels.
pub(super) fn scale_coordinate(value: u32, scale: Option<f64>) -> u32 {
    match scale {
        Some(factor) if factor.is_finite() && factor > 0.0 => (f64::from(value) * factor)
            .round()
            .clamp(0.0, f64::from(u32::MAX))
            as u32,
        _ => value,
    }
}

/// Helper to build a structured JSON object result from a serializable value.
pub(super) fn json_object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".into(), other);
            map
        }
    }
}
