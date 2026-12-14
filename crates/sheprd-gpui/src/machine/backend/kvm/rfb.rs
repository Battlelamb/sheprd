//! Pure-Rust bounded RFB 3.8 (VNC) client over a private local Unix socket.
//!
//! Speaks directly to QEMU's `-vnc unix:<display.sock>,lossy=off` inside a
//! `0700` runtime directory, negotiating native 32-bit BGRA pixels (matching
//! GPUI's `RenderImage` layout with zero channel swaps), `Raw` + `CopyRect` +
//! `DesktopSize` + `QEMU Extended Key Event` encodings, and forwarding pointer
//! and keyboard events off the UI thread.

use crate::machine::{Error, Result};
use gpui::RenderImage;
use std::{
    io::{Read as _, Write as _},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// Maximum accepted framebuffer side in pixels (8K).
const MAX_DIMENSION: u16 = 8192;
/// Maximum number of rectangles in a single FramebufferUpdate message.
const MAX_RECTS: u16 = 4096;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_POLL: Duration = Duration::from_millis(25);
const READ_POLL: Duration = Duration::from_millis(16);
/// Pause background frame polling when no visible tab has drawn this VM recently.
const ACTIVE_WINDOW: Duration = Duration::from_millis(250);

// RFB encodings.
const ENC_RAW: i32 = 0;
const ENC_COPY_RECT: i32 = 1;
const ENC_DESKTOP_SIZE: i32 = -223;
const ENC_QEMU_EXTENDED_KEY: i32 = -258;

/// Snapshot of the latest guest screen ready for GPUI `img(frame.image.clone())`.
#[derive(Clone)]
pub(crate) struct RfbFrame {
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) image: Arc<RenderImage>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) seq: u64,
}

/// Interactive input event sent from a GPUI machine tab to the guest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RfbInput {
    Pointer {
        x: u16,
        y: u16,
        button_mask: u8,
    },
    Key {
        keysym: u32,
        xt_scancode: Option<u32>,
        down: bool,
    },
}

/// Live local RFB display session for one running KVM VM.
#[derive(Clone)]
pub(crate) struct RfbSession {
    pub(crate) feed: crate::display::recording::Feed,
    latest: Arc<Mutex<Option<RfbFrame>>>,
    input_tx: Sender<RfbInput>,
    last_drawn: Arc<Mutex<Option<Instant>>>,
    stop: Arc<AtomicBool>,
}

impl RfbSession {
    /// Connects to `display_sock` on a background thread and invokes `on_frame`
    /// whenever a new framebuffer snapshot is ready.
    pub(crate) fn start(
        display_sock: PathBuf,
        on_frame: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let latest = Arc::new(Mutex::new(None));
        let (input_tx, input_rx) = mpsc::channel();
        let last_drawn = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));

        let feed = crate::display::recording::Feed::default();
        let feed_worker = feed.clone();
        let latest_worker = latest.clone();
        let last_drawn_worker = last_drawn.clone();
        let stop_worker = stop.clone();

        thread::Builder::new()
            .name("sheprd-rfb".to_owned())
            .spawn(move || {
                run_session(
                    &display_sock,
                    latest_worker,
                    &feed_worker,
                    input_rx,
                    last_drawn_worker,
                    stop_worker,
                    on_frame,
                );
                feed_worker.end();
            })
            .map_err(|source| Error::Framework(format!("cannot spawn RFB thread: {source}")))?;

        Ok(Self {
            latest,
            feed,
            input_tx,
            last_drawn,
            stop,
        })
    }

    /// Returns the most recent framebuffer snapshot, if any.
    pub(crate) fn frame(&self) -> Option<RfbFrame> {
        self.latest.lock().ok().and_then(|guard| guard.clone())
    }

    /// Stamps that a visible tab just rendered this VM so RFB continues
    /// fetching incremental updates; hidden or closed tabs pause automatically.
    pub(crate) fn mark_drawn(&self) {
        if let Ok(mut guard) = self.last_drawn.lock() {
            *guard = Some(Instant::now());
        }
    }

    /// Sends a pointer or keyboard event to the guest.
    pub(crate) fn send_input(&self, input: RfbInput) {
        let _ = self.input_tx.send(input);
    }

    /// Stops the RFB session thread cleanly.
    pub(crate) fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn has_ever_been_drawn(last_drawn: &Arc<Mutex<Option<Instant>>>) -> bool {
    last_drawn.lock().ok().is_some_and(|guard| guard.is_some())
}

fn is_recently_drawn(last_drawn: &Arc<Mutex<Option<Instant>>>) -> bool {
    last_drawn
        .lock()
        .ok()
        .and_then(|guard| *guard)
        .is_some_and(|at| at.elapsed() < ACTIVE_WINDOW)
}

fn run_session(
    sock: &Path,
    latest: Arc<Mutex<Option<RfbFrame>>>,
    feed: &crate::display::recording::Feed,
    input_rx: Receiver<RfbInput>,
    last_drawn: Arc<Mutex<Option<Instant>>>,
    stop: Arc<AtomicBool>,
    on_frame: impl Fn(),
) {
    let Ok(mut stream) = connect_with_retry(sock, CONNECT_TIMEOUT, &stop) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(READ_POLL));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let Ok((mut width, mut height)) = handshake(&mut stream) else {
        return;
    };
    if send_pixel_format_bgra(&mut stream).is_err() || send_encodings(&mut stream).is_err() {
        return;
    }

    let mut buffer = allocate_framebuffer(width, height);
    let mut seq: u64 = 0;
    let mut qemu_extended_keys = false;
    let mut update_in_flight = false;
    let mut has_published_frame = false;
    let mut needs_full_refresh = true;

    while !stop.load(Ordering::Relaxed) {
        // Drain any queued interactive input events immediately.
        while let Ok(event) = input_rx.try_recv() {
            if write_input(&mut stream, event, qemu_extended_keys).is_err() {
                return;
            }
        }

        // Always deliver the first pixel frame (and any pending post-resize
        // full refresh) once any tab has drawn this VM — even if the handshake
        // or initial pseudo-rectangles (such as QEMU's `ENC_QEMU_EXTENDED_KEY`)
        // took longer than `ACTIVE_WINDOW`. Gate subsequent incremental polls
        // on recent tab draws so hidden tabs stay idle.
        let want_update = ((!has_published_frame || needs_full_refresh)
            && has_ever_been_drawn(&last_drawn))
            || is_recently_drawn(&last_drawn);
        if !update_in_flight && want_update {
            let incremental = !needs_full_refresh;
            if request_update(&mut stream, incremental, width, height).is_err() {
                return;
            }
            update_in_flight = true;
        }

        let mut msg_type = [0u8; 1];
        match stream.read_exact(&mut msg_type) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(_) => return,
        }

        match msg_type[0] {
            // FramebufferUpdate
            0 => {
                update_in_flight = false;
                let Ok(outcome) = read_framebuffer_update(
                    &mut stream,
                    &mut width,
                    &mut height,
                    &mut buffer,
                    &mut qemu_extended_keys,
                ) else {
                    return;
                };
                if outcome.needs_full_refresh {
                    needs_full_refresh = true;
                }
                if outcome.has_pixels
                    && width > 0
                    && height > 0
                    && let Some(rgba) = image::RgbaImage::from_raw(
                        u32::from(width),
                        u32::from(height),
                        buffer.clone(),
                    )
                {
                    seq = seq.saturating_add(1);
                    let frame = RfbFrame {
                        width,
                        height,
                        image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
                        seq,
                    };
                    feed.bgra(frame.image.clone());
                    if let Ok(mut guard) = latest.lock() {
                        *guard = Some(frame);
                    }
                    has_published_frame = true;
                    if !outcome.needs_full_refresh {
                        needs_full_refresh = false;
                    }
                    on_frame();
                }
            }
            // SetColourMapEntries: ignore (we use true-color BGRA).
            1 => {
                if skip_colour_map(&mut stream).is_err() {
                    return;
                }
            }
            // Bell: ignore.
            2 => {}
            // ServerCutText: drain bounded text.
            3 => {
                if skip_cut_text(&mut stream).is_err() {
                    return;
                }
            }
            _ => return,
        }
    }
}

fn connect_with_retry(
    path: &Path,
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<UnixStream> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "RFB session stopped",
            ));
        }
        match UnixStream::connect(path) {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                thread::sleep(CONNECT_POLL);
            }
        }
    }
}

/// Performs RFB 3.8 handshake with SecurityType::None and returns initial `(width, height)`.
fn handshake(stream: &mut UnixStream) -> std::io::Result<(u16, u16)> {
    let mut version = [0u8; 12];
    read_exact_blocking(stream, &mut version)?;
    if !version.starts_with(b"RFB ") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid RFB greeting",
        ));
    }
    stream.write_all(b"RFB 003.008\n")?;
    stream.flush()?;

    // Security types offered by server.
    let mut count = [0u8; 1];
    read_exact_blocking(stream, &mut count)?;
    if count[0] == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "RFB server offered no security types",
        ));
    }
    let mut types = vec![0u8; usize::from(count[0])];
    read_exact_blocking(stream, &mut types)?;
    if !types.contains(&1) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "RFB server does not allow None auth on local Unix socket",
        ));
    }
    // Select SecurityType::None (1).
    stream.write_all(&[1])?;
    stream.flush()?;

    let mut security_result = [0u8; 4];
    read_exact_blocking(stream, &mut security_result)?;
    if u32::from_be_bytes(security_result) != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "RFB security handshake failed",
        ));
    }

    // ClientInit: shared-flag = 1 so multiple tabs can view the same VM.
    stream.write_all(&[1])?;
    stream.flush()?;

    // ServerInit: 2 width + 2 height + 16 pixel-format + 4 name-length.
    let mut init = [0u8; 24];
    read_exact_blocking(stream, &mut init)?;
    let width = u16::from_be_bytes([init[0], init[1]]);
    let height = u16::from_be_bytes([init[2], init[3]]);
    let name_len = u32::from_be_bytes([init[20], init[21], init[22], init[23]]) as usize;
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "RFB framebuffer dimensions out of bounds",
        ));
    }
    if name_len > 4096 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "RFB desktop name too long",
        ));
    }
    if name_len > 0 {
        let mut name = vec![0u8; name_len];
        read_exact_blocking(stream, &mut name)?;
    }
    Ok((width, height))
}

/// Requests 32-bit little-endian BGRA pixels directly matching GPUI's `RenderImage`.
fn send_pixel_format_bgra(stream: &mut UnixStream) -> std::io::Result<()> {
    let mut msg = [0u8; 20];
    msg[0] = 0; // SetPixelFormat
    msg[4] = 32; // bits-per-pixel
    msg[5] = 24; // depth
    msg[6] = 0; // big-endian-flag = false (little endian)
    msg[7] = 1; // true-colour-flag = true
    msg[8..10].copy_from_slice(&255u16.to_be_bytes()); // red-max
    msg[10..12].copy_from_slice(&255u16.to_be_bytes()); // green-max
    msg[12..14].copy_from_slice(&255u16.to_be_bytes()); // blue-max
    msg[14] = 16; // red-shift (byte 2 in LE => BGRA)
    msg[15] = 8; // green-shift (byte 1)
    msg[16] = 0; // blue-shift (byte 0)
    stream.write_all(&msg)?;
    stream.flush()
}

fn send_encodings(stream: &mut UnixStream) -> std::io::Result<()> {
    let encodings = [
        ENC_COPY_RECT,
        ENC_RAW,
        ENC_DESKTOP_SIZE,
        ENC_QEMU_EXTENDED_KEY,
    ];
    let mut msg = Vec::with_capacity(4 + encodings.len() * 4);
    msg.push(2); // SetEncodings
    msg.push(0); // padding
    let count = u16::try_from(encodings.len()).unwrap_or(0);
    msg.extend_from_slice(&count.to_be_bytes());
    for enc in encodings {
        msg.extend_from_slice(&enc.to_be_bytes());
    }
    stream.write_all(&msg)?;
    stream.flush()
}

fn request_update(
    stream: &mut UnixStream,
    incremental: bool,
    width: u16,
    height: u16,
) -> std::io::Result<()> {
    let mut msg = [0u8; 10];
    msg[0] = 3; // FramebufferUpdateRequest
    msg[1] = u8::from(incremental);
    msg[2..4].copy_from_slice(&0u16.to_be_bytes());
    msg[4..6].copy_from_slice(&0u16.to_be_bytes());
    msg[6..8].copy_from_slice(&width.to_be_bytes());
    msg[8..10].copy_from_slice(&height.to_be_bytes());
    stream.write_all(&msg)?;
    stream.flush()
}

fn write_input(
    stream: &mut UnixStream,
    input: RfbInput,
    qemu_extended_keys: bool,
) -> std::io::Result<()> {
    match input {
        RfbInput::Pointer { x, y, button_mask } => {
            let mut msg = [0u8; 6];
            msg[0] = 5; // PointerEvent
            msg[1] = button_mask;
            msg[2..4].copy_from_slice(&x.to_be_bytes());
            msg[4..6].copy_from_slice(&y.to_be_bytes());
            stream.write_all(&msg)?;
        }
        RfbInput::Key {
            keysym,
            xt_scancode: Some(scancode),
            down,
        } if qemu_extended_keys => {
            let mut msg = [0u8; 12];
            msg[0] = 255; // QEMU client message
            msg[1] = 0; // submessage: Extended Key Event
            msg[2..4].copy_from_slice(&u16::from(down).to_be_bytes());
            msg[4..8].copy_from_slice(&keysym.to_be_bytes());
            msg[8..12].copy_from_slice(&scancode.to_be_bytes());
            stream.write_all(&msg)?;
        }
        RfbInput::Key { keysym, down, .. } => {
            let mut msg = [0u8; 8];
            msg[0] = 4; // KeyEvent
            msg[1] = u8::from(down);
            msg[4..8].copy_from_slice(&keysym.to_be_bytes());
            stream.write_all(&msg)?;
        }
    }
    stream.flush()
}

struct UpdateOutcome {
    /// True when at least one pixel-bearing rectangle (`Raw` or `CopyRect`)
    /// was applied to the current framebuffer.
    has_pixels: bool,
    /// True when a `DesktopSize` resize happened without a subsequent full
    /// pixel rectangle in the same update, requiring a non-incremental refresh.
    needs_full_refresh: bool,
}

fn read_framebuffer_update(
    stream: &mut UnixStream,
    width: &mut u16,
    height: &mut u16,
    buffer: &mut Vec<u8>,
    qemu_extended_keys: &mut bool,
) -> std::io::Result<UpdateOutcome> {
    let mut header = [0u8; 3];
    read_exact_blocking(stream, &mut header)?;
    let rect_count = u16::from_be_bytes([header[1], header[2]]);
    if rect_count > MAX_RECTS {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "too many RFB rectangles",
        ));
    }

    let mut has_pixels = false;
    let mut needs_full_refresh = false;
    for _ in 0..rect_count {
        let mut rect = [0u8; 12];
        read_exact_blocking(stream, &mut rect)?;
        let rx = u16::from_be_bytes([rect[0], rect[1]]);
        let ry = u16::from_be_bytes([rect[2], rect[3]]);
        let rw = u16::from_be_bytes([rect[4], rect[5]]);
        let rh = u16::from_be_bytes([rect[6], rect[7]]);
        let encoding = i32::from_be_bytes([rect[8], rect[9], rect[10], rect[11]]);

        match encoding {
            ENC_QEMU_EXTENDED_KEY => {
                *qemu_extended_keys = true;
            }
            ENC_DESKTOP_SIZE => {
                if rw == 0 || rh == 0 || rw > MAX_DIMENSION || rh > MAX_DIMENSION {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "invalid RFB DesktopSize",
                    ));
                }
                *width = rw;
                *height = rh;
                *buffer = allocate_framebuffer(rw, rh);
                has_pixels = false;
                needs_full_refresh = true;
            }
            ENC_RAW => {
                let row_bytes = usize::from(rw).saturating_mul(4);
                let total_bytes = row_bytes.saturating_mul(usize::from(rh));
                let mut raw = vec![0u8; total_bytes];
                read_exact_blocking(stream, &mut raw)?;
                if rw > 0 && rh > 0 {
                    blit_raw(buffer, *width, *height, rx, ry, rw, rh, &raw);
                    has_pixels = true;
                    if rx == 0 && ry == 0 && rw == *width && rh == *height {
                        needs_full_refresh = false;
                    }
                }
            }
            ENC_COPY_RECT => {
                let mut src = [0u8; 4];
                read_exact_blocking(stream, &mut src)?;
                let sx = u16::from_be_bytes([src[0], src[1]]);
                let sy = u16::from_be_bytes([src[2], src[3]]);
                copy_rect(buffer, *width, *height, sx, sy, rx, ry, rw, rh);
                has_pixels = true;
            }
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unsupported RFB encoding {encoding}"),
                ));
            }
        }
    }
    Ok(UpdateOutcome {
        has_pixels,
        needs_full_refresh,
    })
}

fn allocate_framebuffer(width: u16, height: u16) -> Vec<u8> {
    let pixels = usize::from(width).saturating_mul(usize::from(height));
    let mut buf = vec![0u8; pixels.saturating_mul(4)];
    for px in buf.as_chunks_mut::<4>().0 {
        px[3] = 0xFF;
    }
    buf
}

#[allow(clippy::too_many_arguments)]
fn blit_raw(dst: &mut [u8], fb_w: u16, fb_h: u16, rx: u16, ry: u16, rw: u16, rh: u16, raw: &[u8]) {
    let fb_w = usize::from(fb_w);
    let fb_h = usize::from(fb_h);
    let rx = usize::from(rx);
    let ry = usize::from(ry);
    let rw = usize::from(rw);
    let rh = usize::from(rh);
    let src_stride = rw.saturating_mul(4);
    let dst_stride = fb_w.saturating_mul(4);

    for row in 0..rh {
        let dy = ry.saturating_add(row);
        if dy >= fb_h || rx >= fb_w {
            break;
        }
        let copy_cols = rw.min(fb_w.saturating_sub(rx));
        let copy_bytes = copy_cols.saturating_mul(4);
        let src_start = row.saturating_mul(src_stride);
        let dst_start = dy
            .saturating_mul(dst_stride)
            .saturating_add(rx.saturating_mul(4));
        if let (Some(src_slice), Some(dst_slice)) = (
            raw.get(src_start..src_start + copy_bytes),
            dst.get_mut(dst_start..dst_start + copy_bytes),
        ) {
            dst_slice.copy_from_slice(src_slice);
            for pixel in dst_slice.as_chunks_mut::<4>().0 {
                pixel[3] = 0xFF;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn copy_rect(
    fb: &mut [u8],
    fb_w: u16,
    fb_h: u16,
    sx: u16,
    sy: u16,
    dx: u16,
    dy: u16,
    w: u16,
    h: u16,
) {
    let fb_w = usize::from(fb_w);
    let fb_h = usize::from(fb_h);
    let stride = fb_w.saturating_mul(4);
    let w = usize::from(w);
    let h = usize::from(h);
    let sx = usize::from(sx);
    let sy = usize::from(sy);
    let dx = usize::from(dx);
    let dy = usize::from(dy);

    let mut temp = vec![0u8; w.saturating_mul(h).saturating_mul(4)];
    for row in 0..h {
        let y = sy.saturating_add(row);
        if y >= fb_h || sx >= fb_w {
            break;
        }
        let cols = w.min(fb_w.saturating_sub(sx));
        let bytes = cols.saturating_mul(4);
        let src_start = y
            .saturating_mul(stride)
            .saturating_add(sx.saturating_mul(4));
        let tmp_start = row.saturating_mul(w.saturating_mul(4));
        if let (Some(src_slice), Some(tmp_slice)) = (
            fb.get(src_start..src_start + bytes),
            temp.get_mut(tmp_start..tmp_start + bytes),
        ) {
            tmp_slice.copy_from_slice(src_slice);
        }
    }
    blit_raw(
        fb,
        fb_w as u16,
        fb_h as u16,
        dx as u16,
        dy as u16,
        w as u16,
        h as u16,
        &temp,
    );
}

fn skip_colour_map(stream: &mut UnixStream) -> std::io::Result<()> {
    let mut header = [0u8; 5];
    read_exact_blocking(stream, &mut header)?;
    let count = usize::from(u16::from_be_bytes([header[3], header[4]]));
    let mut discard = vec![0u8; count.saturating_mul(6)];
    read_exact_blocking(stream, &mut discard)
}

fn skip_cut_text(stream: &mut UnixStream) -> std::io::Result<()> {
    let mut header = [0u8; 7];
    read_exact_blocking(stream, &mut header)?;
    let len = u32::from_be_bytes([header[3], header[4], header[5], header[6]]) as usize;
    if len > 4 << 20 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "RFB cut text too large",
        ));
    }
    let mut discard = vec![0u8; len];
    read_exact_blocking(stream, &mut discard)
}

fn read_exact_blocking(stream: &mut UnixStream, mut buf: &mut [u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        match stream.read(buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "RFB socket closed",
                ));
            }
            Ok(n) => buf = &mut buf[n..],
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
