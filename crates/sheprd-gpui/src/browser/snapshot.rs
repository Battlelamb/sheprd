//! Captures part or all of a page as it looks on screen, for `browser screenshot`
//! and note screenshots.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

/// Longest side of a saved screenshot, in pixels.
pub(crate) const MAX_SIDE: u32 = 2000;

/// Raw screenshot data captured from WebKit on the main thread, ready to be
/// turned into a bounded PNG on a background thread.
#[derive(Debug)]
pub(crate) struct Capture(PlatformCapture);

#[cfg(target_os = "macos")]
#[derive(Debug)]
struct PlatformCapture(Vec<u8>);

#[cfg(target_os = "linux")]
#[derive(Debug)]
struct PlatformCapture(linux::Argb32Buffer);

#[cfg(target_os = "macos")]
pub(crate) use macos::{capture, ready};

#[cfg(target_os = "linux")]
pub(crate) use linux::{capture, ready};

#[cfg(target_os = "macos")]
pub(super) fn phone_jpeg(capture: Capture) -> Option<String> {
    use base64::Engine as _;
    let image = macos::decode(&capture.0.0)?
        .thumbnail(1280, 1280)
        .into_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 70)
        .encode_image(&image)
        .ok()?;
    (bytes.len() <= sheprd_remote_control::control::machines::MAX_FRAME_JPEG_BYTES)
        .then(|| base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Turns a main-thread capture into PNG bytes, scaled down to at most
/// [`MAX_SIDE`] pixels a side. Decoding and encoding belong on a background
/// thread.
pub(crate) fn png(capture: &Capture) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    let image = macos::decode(&capture.0.0)?;
    #[cfg(target_os = "linux")]
    let image = linux::decode(&capture.0.0)?;
    encode_png(image)
}

/// Scales `image` down to at most [`MAX_SIDE`] pixels on its longest side
/// (preserving aspect ratio) and encodes it as PNG.
fn encode_png(image: image::DynamicImage) -> Option<Vec<u8>> {
    let image = if image.width().max(image.height()) > MAX_SIDE {
        image.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
    Some(bytes.into_inner())
}

#[cfg(test)]
impl Capture {
    /// Builds a valid solid-color capture for unit tests.
    pub(crate) fn test_valid(width: u32, height: u32) -> Self {
        #[cfg(target_os = "macos")]
        {
            Self(PlatformCapture(macos::test_tiff(width, height)))
        }
        #[cfg(target_os = "linux")]
        {
            Self(PlatformCapture(linux::test_argb32(
                width,
                height,
                [10, 20, 30, 255],
            )))
        }
    }

    /// Builds a malformed capture that [`png`] rejects.
    pub(crate) fn test_invalid() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self(PlatformCapture(b"not a tiff".to_vec()))
        }
        #[cfg(target_os = "linux")]
        {
            Self(PlatformCapture(linux::Argb32Buffer {
                data: Vec::new(),
                width: 4,
                height: 4,
                stride: 16,
                crop: None,
            }))
        }
    }
}

#[cfg(test)]
mod tests;
