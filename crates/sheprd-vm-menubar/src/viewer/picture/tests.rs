use super::*;

/// A minimal JPEG: SOI, an APP0 segment, then a frame header of `marker`.
fn jpeg(marker: u8, width: u16, height: u16) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8];
    bytes.extend([0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
    // Fill bytes before the next marker are allowed.
    bytes.extend([0xFF, 0xFF, marker, 0x00, 0x0B, 0x08]);
    bytes.extend(height.to_be_bytes());
    bytes.extend(width.to_be_bytes());
    bytes.extend([0x01, 0x01, 0x11, 0x00]);
    bytes.extend([0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
    bytes
}

#[test]
fn reads_the_size_a_jpeg_declares() {
    assert_eq!(jpeg_size(&jpeg(0xC0, 1920, 1080)), Some((1920, 1080)));
    assert_eq!(jpeg_size(&jpeg(0xC2, 640, 360)), Some((640, 360)));
}

#[test]
fn refuses_what_is_not_a_plain_jpeg() {
    assert_eq!(jpeg_size(b"\x89PNG\r\n\x1a\n"), None);
    assert_eq!(jpeg_size(b"II*\0"), None);
    assert_eq!(jpeg_size(&[0xFF, 0xD8]), None);
    // Lossless and arithmetic-coded frames.
    assert_eq!(jpeg_size(&jpeg(0xC3, 10, 10)), None);
    assert_eq!(jpeg_size(&jpeg(0xC9, 10, 10)), None);
    // A height left for a later DNL segment.
    assert_eq!(jpeg_size(&jpeg(0xC0, 10, 0)), None);
    // Image data before any frame header.
    assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02]), None);
    // A segment claiming a length too short to hold itself.
    assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01]), None);
    // Cut off mid-header.
    let mut cut = jpeg(0xC0, 10, 10);
    cut.truncate(14);
    assert_eq!(jpeg_size(&cut), None);
}

#[test]
fn a_frame_must_fit_the_screen_and_the_width_asked() {
    let screen = (2560, 1440);
    assert!(frame_fits(&jpeg(0xC0, 1920, 1080), screen, 1920));
    // A screen narrower than asked comes back unscaled.
    assert!(frame_fits(&jpeg(0xC0, 1280, 800), (1280, 800), 1920));
    // A small file declaring a huge picture.
    assert!(!frame_fits(&jpeg(0xC0, 65_535, 65_535), screen, 1920));
    assert!(!frame_fits(&jpeg(0xC0, 1920, 1441), screen, 1920));
    assert!(!frame_fits(&jpeg(0xC0, 2560, 1440), screen, 1920));
    // The reported screen itself must be possible.
    assert!(!frame_fits(&jpeg(0xC0, 100, 100), (16_384, 16_384), 1920));
}

#[test]
fn screen_sizes_are_bounded_by_side_and_by_pixels() {
    assert!(valid_screen_size(2560, 1440));
    assert!(valid_screen_size(7680, 4320));
    assert!(!valid_screen_size(0, 1440));
    assert!(!valid_screen_size(2560, 16_385));
    assert!(!valid_screen_size(16_384, 16_384));
}
