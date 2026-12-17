//! Composite GIFs on the visual worker. GPUI loops the resulting frames
//! independently of the file's repeat count.

use super::MAX_DECODE_BYTES;
use crate::terminal_painter::fit_bgra;
use image::{
    AnimationDecoder, Delay, Frame, ImageDecoder, Limits, codecs::gif::GifDecoder, imageops,
};
use std::io::Cursor;

// Also bound work and frame metadata for tiny, highly compressed GIFs.
const MAX_FRAMES: usize = 512;

pub(super) fn frames(bytes: &[u8], limits: Limits) -> Option<((u32, u32), Vec<Frame>)> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes)).ok()?;
    decoder.set_limits(limits).ok()?;
    let size = decoder.dimensions();
    let frames = collect(decoder.into_frames(), MAX_DECODE_BYTES)?;
    let frames = frames
        .into_iter()
        .map(|frame| {
            let delay = match frame.delay().numer_denom_ms() {
                (0, _) => Delay::from_numer_denom_ms(100, 1),
                _ => frame.delay(),
            };
            Frame::from_parts(fit_bgra(frame.into_buffer()), 0, 0, delay)
        })
        .collect();
    Some((size, frames))
}

fn collect(source: image::Frames<'_>, budget: u64) -> Option<Vec<Frame>> {
    let mut frames: Vec<Frame> = Vec::new();
    let mut half_size = false;
    for result in source {
        let mut frame = result.ok()?;
        if frames.len() >= MAX_FRAMES {
            return None;
        }
        // The decoder limits its compositing buffers, but does not account
        // for frames retained by the caller. Reduce resolution once for long
        // recordings, keeping the original layout size and every delay.
        let count = frames.len() as u64 + 1;
        if !half_size && frame.buffer().len() as u64 * count > budget {
            half_size = true;
            for previous in &mut frames {
                halve(previous);
            }
        }
        if half_size {
            halve(&mut frame);
        }
        if frame.buffer().len() as u64 * count > budget {
            return None;
        }
        frames.push(frame);
    }
    (!frames.is_empty()).then_some(frames)
}

fn halve(frame: &mut Frame) {
    let (width, height) = frame.buffer().dimensions();
    *frame.buffer_mut() =
        imageops::thumbnail(frame.buffer(), width.div_ceil(2), height.div_ceil(2));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(count: usize) -> image::Frames<'static> {
        image::Frames::new(Box::new(
            (0..count).map(|_| Ok(Frame::new(image::RgbaImage::new(4, 2)))),
        ))
    }

    #[test]
    fn shrinks_the_whole_sequence_or_falls_back_without_looping_a_prefix() {
        let Some(frames) = collect(source(3), 64) else {
            panic!("three half-size frames should fit");
        };
        assert_eq!(frames.len(), 3);
        assert!(
            frames
                .iter()
                .all(|frame| frame.buffer().dimensions() == (2, 1))
        );
        assert!(collect(source(9), 64).is_none());
    }

    #[test]
    fn a_long_gif_still_opens_and_saves_as_the_original() -> image::ImageResult<()> {
        let mut bytes = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut bytes)
            .try_encode_frames(source(MAX_FRAMES + 1))?;
        let Ok(drawn) = super::super::decode_file(bytes.clone()) else {
            panic!("expected the first frame");
        };
        assert_eq!(drawn.texture.frame_count(), 1);
        assert_eq!(
            drawn.encoded.as_ref().map(|image| &image.bytes),
            Some(&bytes)
        );
        Ok(())
    }
}
