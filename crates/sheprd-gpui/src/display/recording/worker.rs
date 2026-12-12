//! The stream producer never waits on encoding, disk, or a full queue.
//! Disconnecting the sender drains the bounded tail, even on viewer close.
use super::{
    Error,
    mp4::{MAX_SECONDS, Movie},
};
#[cfg(target_os = "linux")]
use gpui::RenderImage;
use sheprd_chat_protocol::screen::{StreamSpec, jpeg_sof_dimensions};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

pub(super) fn stream_spec() -> StreamSpec {
    StreamSpec::new(2560, 85, 60)
}

#[derive(Clone)]
pub(super) enum Frame {
    // The source dimensions are independent of the encoded preview size.
    Jpeg(Arc<[u8]>, (u32, u32)),
    Preview(Arc<[u8]>, (u32, u32)),
    #[cfg(target_os = "linux")]
    Bgra(Arc<RenderImage>),
}

impl Frame {
    fn screen(&self) -> (u32, u32) {
        match self {
            Self::Jpeg(_, size) | Self::Preview(_, size) => *size,
            #[cfg(target_os = "linux")]
            Self::Bgra(image) => {
                let size = image.size(0);
                (size.width.0 as u32, size.height.0 as u32)
            }
        }
    }

    fn jpeg(self) -> Result<Arc<[u8]>, Error> {
        match self {
            Self::Jpeg(bytes, _) | Self::Preview(bytes, _) => Ok(bytes),
            #[cfg(target_os = "linux")]
            Self::Bgra(image) => {
                let size = image.size(0);
                let (pixels, tail) = image.as_bytes(0).ok_or(Error::Frame)?.as_chunks::<4>();
                if !tail.is_empty()
                    || pixels.len() != size.width.0 as usize * size.height.0 as usize
                {
                    return Err(Error::Frame);
                }
                let mut rgb = Vec::with_capacity(pixels.len() * 3);
                for &[blue, green, red, _] in pixels {
                    rgb.extend([red, green, blue]);
                }
                let mut bytes = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90).encode(
                    &rgb,
                    size.width.0 as u32,
                    size.height.0 as u32,
                    image::ExtendedColorType::Rgb8,
                )?;
                Ok(bytes.into())
            }
        }
    }
}

type Sample = (u32, Frame);
pub(super) type Outcome = Result<PathBuf, Error>;

pub(super) fn folder() -> Result<PathBuf, Error> {
    let home = std::env::home_dir().ok_or(Error::NoHome)?;
    Ok(home
        .join(if cfg!(target_os = "macos") {
            "Movies"
        } else {
            "Videos"
        })
        .join("Sheprd"))
}

pub(super) struct Session {
    started: Instant,
    end: OnceLock<u32>,
    tx: Mutex<Option<SyncSender<Sample>>>,
}

impl Session {
    pub(super) fn start(
        initial: Frame,
        destination: impl FnOnce() -> Result<PathBuf, Error> + Send + 'static,
    ) -> Result<(Arc<Self>, Receiver<Outcome>), Error> {
        // A KVM framebuffer is much larger than a compressed stream frame.
        let capacity = if matches!(initial, Frame::Jpeg(..) | Frame::Preview(..)) {
            4
        } else {
            1
        };
        let (tx, rx) = mpsc::sync_channel(capacity);
        let session = Arc::new(Self {
            started: Instant::now(),
            end: OnceLock::new(),
            tx: Mutex::new(Some(tx)),
        });
        let writer = session.clone();
        let (done, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("sheprd-record".into())
            .spawn(move || {
                let result = destination().and_then(|folder| write(&folder, initial, &writer, rx));
                writer.stop();
                let _ = done.send(result);
            })?;
        Ok((session, result))
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub(super) fn active(&self) -> bool {
        self.end.get().is_none()
    }

    pub(super) fn stop(&self) {
        self.end.get_or_init(|| ticks(self.elapsed()));
        self.tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    pub(super) fn send(&self, frame: Frame) {
        if let Some(tx) = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let _ = tx.try_send((ticks(self.elapsed()), frame));
        }
    }
}

fn ticks(elapsed: Duration) -> u32 {
    ((elapsed.as_micros() * 60 + 500_000) / 1_000_000).min(u128::from(MAX_SECONDS * 60)) as u32
}

// Even an hour of 60 Hz video has at most 216,000 samples. Reserve
// 4 MiB for the header, fixed boxes and 12 bytes per sample in stts/stsz.
const MEDIA_BUDGET: u64 = (4096 - 4) * 1024 * 1024;

fn write(folder: &Path, initial: Frame, session: &Session, rx: Receiver<Sample>) -> Outcome {
    write_limited(folder, initial, session, rx, MEDIA_BUDGET)
}

fn write_limited(
    folder: &Path,
    initial: Frame,
    session: &Session,
    rx: Receiver<Sample>,
    budget: u64,
) -> Outcome {
    std::fs::create_dir_all(folder)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".sheprd-")
        .tempfile_in(folder)?;
    let mut movie = Movie::new(temp.as_file_mut())?;
    let screen = initial.screen();
    let polled = matches!(initial, Frame::Preview(..));
    let first = initial.jpeg()?;
    let mut size = jpeg_sof_dimensions(&first).ok_or(Error::Frame)?;
    let target = stream_spec().width.min(screen.0.max(screen.1));
    // The cached frame predates Record, even if it already has the target size.
    let mut upgrading = true;
    let mut remaining = budget.checked_sub(first.len() as u64).ok_or(Error::Frame)?;
    movie.push(0, &first)?;
    drop(first);
    let limit = Duration::from_secs(MAX_SECONDS.into());
    while let Ok((at, frame)) = rx.recv_timeout(limit.saturating_sub(session.elapsed())) {
        if at >= MAX_SECONDS * 60 {
            break;
        }
        if frame.screen() != screen {
            break;
        }
        let bytes = frame.jpeg()?;
        let Some(left) = remaining.checked_sub(bytes.len() as u64) else {
            break;
        };
        remaining = left;
        let next = jpeg_sof_dimensions(&bytes).ok_or(Error::Frame)?;
        // A stream can pass through several outstanding preview profiles
        // before reaching the recording bound. Polled sources instead
        // identify the first recording response explicitly, even in Eco.
        if next != size {
            if !upgrading || next.0.cmp(&next.1) != size.0.cmp(&size.1) {
                break;
            }
            if !polled && next.0.max(next.1) <= size.0.max(size.1) {
                // A pending compact/Eco request can also arrive out of order.
                continue;
            }
            drop(movie);
            temp.as_file_mut().set_len(0)?;
            std::io::Seek::rewind(temp.as_file_mut())?;
            movie = Movie::new(temp.as_file_mut())?;
            movie.push(0, &bytes)?;
            size = next;
        } else {
            movie.push(at, &bytes)?;
        }
        upgrading = !polled && size.0.max(size.1) < target;
    }
    session.stop();
    movie.finish(session.end.get().copied().unwrap_or(1), size)?;
    temp.as_file().sync_all()?;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
    let suffix = temp
        .path()
        .file_name()
        .ok_or(Error::NoHome)?
        .to_string_lossy();
    let path = folder.join(format!(
        "Recording {stamp} {}.mp4",
        suffix.trim_start_matches(".sheprd-")
    ));
    temp.persist_noclobber(&path).map_err(|e| e.error)?;
    Ok(path)
}

#[cfg(test)]
mod tests;
