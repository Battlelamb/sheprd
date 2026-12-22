//! Checks on the pictures a guest sends before AppKit decodes them.
//!
//! The guest is untrusted. `NSImage` picks a decoder from the bytes and
//! allocates whatever size their header declares, so only the promised
//! format, at a size a real screen could have, may reach it.

/// Largest guest screen side accepted, as for screenshots.
const MAX_SCREEN_SIDE: u32 = 16_384;
/// Most pixels a picture may decode to (an 8K screen is about 33 million),
/// bounding the bitmap AppKit allocates to about 160 MB.
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// The narrowest frame the guest agent scales to, whatever was asked.
const MIN_FRAME_WIDTH: u32 = 160;

/// Whether a guest-reported screen size is one a real display could have.
pub fn valid_screen_size(width: u32, height: u32) -> bool {
    (1..=MAX_SCREEN_SIDE).contains(&width)
        && (1..=MAX_SCREEN_SIDE).contains(&height)
        && u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS
}

/// Whether a `frame` reply's JPEG is one the agent could have sent for a
/// screen of `screen` pixels asked at `requested_width`: a baseline or
/// progressive JPEG, never larger than the screen or wider than asked.
pub fn frame_fits(jpeg: &[u8], screen: (u32, u32), requested_width: u32) -> bool {
    let Some((width, height)) = jpeg_size(jpeg) else {
        return false;
    };
    valid_screen_size(screen.0, screen.1)
        && width <= screen.0
        && height <= screen.1
        && width <= requested_width.max(MIN_FRAME_WIDTH)
}

/// The width and height a JPEG's frame header declares, for baseline,
/// extended, and progressive JPEGs; `None` for anything else.
pub fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let byte = |at: usize| bytes.get(at).copied();
    let word = |at: usize| Some(u16::from_be_bytes([byte(at)?, byte(at + 1)?]));
    let mut at = 2;
    loop {
        if byte(at)? != 0xFF {
            return None;
        }
        // Any number of fill bytes may precede a marker.
        while byte(at + 1)? == 0xFF {
            at += 1;
        }
        let marker = byte(at + 1)?;
        at += 2;
        match marker {
            // Markers without a length.
            0x01 | 0xD0..=0xD7 => continue,
            // Image data or the end before any frame header, or another
            // image start: not a picture this viewer shows.
            0xD8..=0xDA => return None,
            // Baseline, extended sequential, and progressive frame headers:
            // length, precision, height, width.
            0xC0..=0xC2 => {
                let (height, width) = (word(at + 3)?, word(at + 5)?);
                return (height > 0 && width > 0).then(|| (u32::from(width), u32::from(height)));
            }
            // Lossless, hierarchical, and arithmetic frames: refused.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            _ => {
                let length = usize::from(word(at)?);
                if length < 2 {
                    return None;
                }
                at += length;
            }
        }
    }
}

#[cfg(test)]
mod tests;
