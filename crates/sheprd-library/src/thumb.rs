//! Small JPEG previews of pictures and of pages as they showed, which
//! travel between computers with their items. A picture is decoded within
//! bounds, since its bytes come from a chat.
use image::{
    DynamicImage, ImageReader, Limits, RgbImage, codecs::jpeg::JpegEncoder, imageops::FilterType,
};
use std::io::Cursor;

/// The most bytes a thumbnail takes.
pub const MAX_THUMB: usize = 48 * 1024;
/// The longest side, enough for a 160 pt card on a 3x screen.
const SIDE: u32 = 480;
const MAX_SIDE: u32 = 16_384;
const MAX_ALLOC: u64 = 256 * 1024 * 1024;

/// A preview of the picture in `bytes`; `None` when it does not decode.
pub(crate) fn of(bytes: &[u8]) -> Option<Vec<u8>> {
    encode(decode(bytes)?)
}

/// A preview of a page from a picture of it as it showed: its top left
/// corner, [`PAGE_SHAPE`] as tall as it is wide where the page reaches, as
/// a card shows where a page starts, its title, rather than a strip of it.
pub(crate) fn of_page(bytes: &[u8]) -> Option<Vec<u8>> {
    let picture = decode(bytes)?;
    let (width, height) = (picture.width(), picture.height());
    let tallest = width.saturating_mul(PAGE_SHAPE.0) / PAGE_SHAPE.1;
    let widest = height.saturating_mul(PAGE_SHAPE.1) / PAGE_SHAPE.0;
    let (width, height) = (width.min(widest.max(1)), height.min(tallest.max(1)));
    encode(picture.crop_imm(0, 0, width, height))
}

/// A page's preview is three fourths as tall as it is wide.
const PAGE_SHAPE: (u32, u32) = (3, 4);

fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    reader.decode().ok()
}

fn encode(picture: DynamicImage) -> Option<Vec<u8>> {
    let small = if picture.width().max(picture.height()) > SIDE {
        picture.resize(SIDE, SIDE, FilterType::Triangle)
    } else {
        picture
    };
    let flat = flatten(&small);
    [78, 60, 40, 20].into_iter().find_map(|quality| {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&flat)
            .ok()?;
        (out.len() <= MAX_THUMB).then_some(out)
    })
}

/// `picture` over white, as JPEG has no transparency.
fn flatten(picture: &DynamicImage) -> RgbImage {
    let picture = picture.to_rgba8();
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [red, green, blue, alpha] = picture.get_pixel(x, y).0;
        let over = |channel: u8| {
            let alpha = u16::from(alpha);
            let mixed = (u16::from(channel) * alpha + 255 * (255 - alpha)) / 255;
            u8::try_from(mixed).unwrap_or(u8::MAX)
        };
        image::Rgb([over(red), over(green), over(blue)])
    })
}
