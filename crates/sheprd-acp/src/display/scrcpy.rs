//! Tier-1 (`scrcpy-server` + `ffmpeg`) and Tier-2 (`screenrecord` + `ffmpeg`)
//! hardware-accelerated Android capture pipelines, falling back transparently
//! to Tier-3 raw RGBA `adb` capture when `ffmpeg` or `scrcpy-server` is absent.

use super::{Error, FrameEmitter, StreamControl, adb, hash_bytes64};
use sheprd_chat_protocol::screen::{MAX_STREAM_JPEG_BYTES, StreamSpec, jpeg_sof_dimensions};
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const DEVICE_SCRCPY_PATH: &str = "/data/local/tmp/sheprd-scrcpy-server.jar";
/// Restart `screenrecord` cleanly before Android's 180-second recording cap.
const SCREENRECORD_ROTATE: Duration = Duration::from_secs(165);

/// RAII child guard that kills and reaps a subprocess on drop so remote hosts
/// never accumulate orphaned `ffmpeg`, `adb`, or `scrcpy-server` processes.
pub(crate) struct ChildGuard(Option<Child>);

impl ChildGuard {
    pub(crate) fn new(child: Child) -> Self {
        Self(Some(child))
    }

    pub(crate) fn as_mut(&mut self) -> Option<&mut Child> {
        self.0.as_mut()
    }

    pub(crate) fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

/// Locates `ffmpeg` in `PATH`.
pub(crate) fn find_ffmpeg() -> Option<PathBuf> {
    find_in_path(if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    })
}

/// Locates a system-installed `scrcpy-server` JAR without bundling stale bytecode.
pub(crate) fn find_scrcpy_server() -> Option<(PathBuf, String)> {
    if let Ok(explicit) = env::var("SHEPRD_SCRCPY_SERVER") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            let ver = detect_scrcpy_version().unwrap_or_else(|| "2.7".into());
            return Some((p, ver));
        }
    }
    let candidates = [
        "/opt/homebrew/share/scrcpy/scrcpy-server",
        "/usr/local/share/scrcpy/scrcpy-server",
        "/usr/share/scrcpy/scrcpy-server",
    ];
    for path in candidates {
        let p = Path::new(path);
        if p.is_file() {
            let ver = detect_scrcpy_version().unwrap_or_else(|| "2.7".into());
            return Some((p.to_path_buf(), ver));
        }
    }
    None
}

fn detect_scrcpy_version() -> Option<String> {
    let scrcpy = find_in_path("scrcpy")?;
    let out = sheprd_client::new_command(&scrcpy)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // First line looks like: "scrcpy 3.1 <https://github.com/Genymobile/scrcpy>"
    let first = text.lines().next()?;
    let ver = first.split_whitespace().nth(1)?;
    if ver
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'a'..=b'z'))
    {
        Some(ver.to_owned())
    } else {
        None
    }
}

pub(crate) fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Streams an Android device using the fastest available tier:
/// Tier 1 (`scrcpy-server` + `ffmpeg`) -> Tier 2 (`screenrecord` + `ffmpeg`) -> Tier 3 (`adb` raw RGBA).
pub(crate) fn stream_android<W: Write>(
    serial: &str,
    control: Arc<StreamControl>,
    emitter: &mut FrameEmitter<W>,
) -> Result<(), Error> {
    adb::check_device_ready(serial)?;
    let (screen_w, screen_h) = probe_android_display_size(serial).unwrap_or((1080, 2400));

    if let (Some(adb_bin), Some(ffmpeg)) = (adb::find_adb_binary(), find_ffmpeg()) {
        if let Some((server_jar, version)) = find_scrcpy_server()
            && stream_via_scrcpy(
                &adb_bin,
                &ffmpeg,
                &server_jar,
                &version,
                serial,
                (screen_w, screen_h),
                control.clone(),
                emitter,
            )
            .is_ok()
        {
            return Ok(());
        }
        if !control.is_stopped() {
            adb::check_device_ready(serial)?;
            if stream_via_screenrecord(
                &adb_bin,
                &ffmpeg,
                serial,
                (screen_w, screen_h),
                control.clone(),
                emitter,
            )
            .is_ok()
            {
                return Ok(());
            }
        }
    }

    if control.is_stopped() {
        return Ok(());
    }
    adb::check_device_ready(serial)?;
    adb::stream_raw_screencap(serial, control, emitter)
}

fn probe_android_display_size(serial: &str) -> Option<(u32, u32)> {
    let adb_bin = adb::find_adb_binary()?;
    let out = sheprd_client::new_command(&adb_bin)
        .args(["-s", serial, "shell", "wm", "size"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // Prefer "Override size: WxH" if present, else "Physical size: WxH".
    let mut found = None;
    for line in text.lines() {
        if let Some(dim) = line.split(':').nth(1) {
            let trimmed = dim.trim();
            if let Some((w, h)) = trimmed.split_once('x')
                && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
                && w > 0
                && h > 0
            {
                found = Some((w, h));
            }
        }
    }
    found
}

#[allow(clippy::too_many_arguments)]
fn stream_via_scrcpy<W: Write>(
    adb_bin: &Path,
    ffmpeg_bin: &Path,
    server_jar: &Path,
    version: &str,
    serial: &str,
    screen_hint: (u32, u32),
    control: Arc<StreamControl>,
    emitter: &mut FrameEmitter<W>,
) -> Result<(), Error> {
    let push = sheprd_client::new_command(adb_bin)
        .args(["-s", serial, "push"])
        .arg(server_jar)
        .arg(DEVICE_SCRCPY_PATH)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !push.success() {
        return Err(Error::Decode("could not push scrcpy-server".into()));
    }

    while !control.is_stopped() {
        let gen_start = control.generation();
        let spec = control.spec();
        let max_size = (spec.width.clamp(160, 2560) & !7).max(160);
        let cmd_str = format!(
            "CLASSPATH={DEVICE_SCRCPY_PATH} app_process / com.genymobile.scrcpy.Server {version} \
             tunnel_forward=false audio=false control=false cleanup=true raw_stream=true \
             max_size={max_size} max_fps={} video_bit_rate=2500000",
            spec.max_fps.clamp(1, 60)
        );
        let mut producer = ChildGuard::new(
            sheprd_client::new_command(adb_bin)
                .args(["-s", serial, "exec-out", &cmd_str])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let Some(h264_stdout) = producer.as_mut().and_then(|c| c.stdout.take()) else {
            return Err(Error::Decode("missing scrcpy stdout pipe".into()));
        };
        let got = pipe_h264_through_ffmpeg(
            ffmpeg_bin,
            h264_stdout,
            spec,
            screen_hint,
            "scrcpy",
            control.clone(),
            gen_start,
            None,
            emitter,
        )?;
        producer.kill_and_wait();
        let reconfigured = control.generation() != gen_start;
        if !got && !reconfigured && !control.is_stopped() {
            return Err(Error::Decode(
                "scrcpy-server produced no video frames".into(),
            ));
        }
        if !reconfigured && !control.is_stopped() {
            // Stream ended unexpectedly without a reconfigure; let caller fall back.
            return Err(Error::Decode("scrcpy-server stream ended".into()));
        }
    }
    Ok(())
}

fn stream_via_screenrecord<W: Write>(
    adb_bin: &Path,
    ffmpeg_bin: &Path,
    serial: &str,
    screen_hint: (u32, u32),
    control: Arc<StreamControl>,
    emitter: &mut FrameEmitter<W>,
) -> Result<(), Error> {
    while !control.is_stopped() {
        let gen_start = control.generation();
        let spec = control.spec();
        let (target_w, target_h) = spec.scaled_dimensions(screen_hint.0, screen_hint.1);
        let size_arg = format!("{target_w}x{target_h}");
        let mut producer = ChildGuard::new(
            sheprd_client::new_command(adb_bin)
                .args([
                    "-s",
                    serial,
                    "exec-out",
                    "screenrecord",
                    "--output-format=h264",
                    "--bit-rate",
                    "2000000",
                    "--size",
                    &size_arg,
                    "-",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let Some(h264_stdout) = producer.as_mut().and_then(|c| c.stdout.take()) else {
            return Err(Error::Decode("missing screenrecord stdout pipe".into()));
        };
        let got = pipe_h264_through_ffmpeg(
            ffmpeg_bin,
            h264_stdout,
            spec,
            screen_hint,
            "screenrecord",
            control.clone(),
            gen_start,
            Some(SCREENRECORD_ROTATE),
            emitter,
        )?;
        producer.kill_and_wait();
        let reconfigured = control.generation() != gen_start;
        if !got && !reconfigured && !control.is_stopped() {
            return Err(Error::Decode(
                "screenrecord produced no video frames".into(),
            ));
        }
    }
    Ok(())
}

/// Converts a quality `20..=95` into ffmpeg's MJPEG `-q:v` (`2..=28`, lower = better).
pub(crate) fn quality_to_ffmpeg_q(quality: u8) -> u8 {
    let clamped = quality.clamp(20, 95);
    let inv = 95 - clamped; // 0..=75
    2 + ((u16::from(inv) * 26) / 75) as u8
}

/// Pipes raw Annex-B H.264 into `ffmpeg` with `mpdecimate` duplicate dropping
/// and portrait-aware downscaling, emitting `SHFM` frames as JPEGs arrive.
#[allow(clippy::too_many_arguments)]
fn pipe_h264_through_ffmpeg<W: Write>(
    ffmpeg_bin: &Path,
    h264_in: std::process::ChildStdout,
    spec: StreamSpec,
    screen_hint: (u32, u32),
    backend: &str,
    control: Arc<StreamControl>,
    gen_start: u64,
    max_duration: Option<Duration>,
    emitter: &mut FrameEmitter<W>,
) -> Result<bool, Error> {
    let q = quality_to_ffmpeg_q(spec.quality).to_string();
    let max_dim = spec.width.clamp(160, 2560);
    // Bound longest edge while preserving aspect ratio and even dimensions.
    let vf = format!(
        "fps={fps},mpdecimate=hi=64*4:lo=64*2:frac=0.05,\
         scale='if(gte(iw,ih),min({max_dim},iw),-2)':'if(gte(iw,ih),-2,min({max_dim},ih))'",
        fps = spec.max_fps.clamp(1, 60),
    );
    let mut ff = ChildGuard::new(
        sheprd_client::new_command(ffmpeg_bin)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
                "-f",
                "h264",
                "-i",
                "pipe:0",
                "-vf",
                &vf,
                "-vsync",
                "vfr",
                "-f",
                "image2pipe",
                "-vcodec",
                "mjpeg",
                "-q:v",
                &q,
                "pipe:1",
            ])
            .stdin(Stdio::from(h264_in))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let Some(mjpeg_out) = ff.as_mut().and_then(|c| c.stdout.take()) else {
        return Err(Error::Decode("missing ffmpeg stdout pipe".into()));
    };
    let res = read_mjpeg_pipe(
        mjpeg_out,
        screen_hint,
        backend,
        control,
        gen_start,
        max_duration,
        emitter,
    );
    ff.kill_and_wait();
    res
}

/// Reads concatenated JPEG frames (SOI `0xFF 0xD8` .. EOI `0xFF 0xD9`) from an
/// `ffmpeg` `image2pipe` stdout stream on a reader thread so heartbeats and
/// `SHCF`/stop wakeups stay responsive even when `mpdecimate` emits 0 frames.
pub(crate) fn read_mjpeg_pipe<R: Read + Send + 'static, W: Write>(
    stream: R,
    screen_hint: (u32, u32),
    backend: &str,
    control: Arc<StreamControl>,
    gen_start: u64,
    max_duration: Option<Duration>,
    emitter: &mut FrameEmitter<W>,
) -> Result<bool, Error> {
    let (tx, rx) = crossbeam_channel::bounded::<Vec<u8>>(2);
    let stop_reader = control.clone();
    let _ = thread::Builder::new()
        .name("sheprd-mjpeg-demux".into())
        .spawn(move || {
            let mut reader = BufReader::with_capacity(64 * 1024, stream);
            while !stop_reader.is_stopped() {
                match read_next_jpeg(&mut reader) {
                    Ok(Some(frame)) => {
                        if tx.send(frame).is_err() {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        });

    let started = Instant::now();
    let mut emitted_any = false;
    loop {
        if control.is_stopped() || control.generation() != gen_start {
            break;
        }
        if max_duration.is_some_and(|d| started.elapsed() >= d) {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(jpeg) => {
                let Some((w, h)) = jpeg_sof_dimensions(&jpeg) else {
                    continue;
                };
                // Report orientation-matched screen dimensions so aspect ratio stays exact.
                let (sw, sh) = match_orientation(screen_hint, (w, h));
                if !emitter.handshake_sent() {
                    emitter.send_handshake(sw, sh, backend)?;
                }
                let hash = hash_bytes64(sw, sh, &jpeg);
                emitter.emit_jpeg(sw, sh, hash, &jpeg, !emitted_any)?;
                emitted_any = true;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if !emitted_any && started.elapsed() > Duration::from_secs(4) {
                    // Producer produced nothing quickly (e.g. unsupported emulator).
                    return Ok(false);
                }
                emitter.maybe_heartbeat()?;
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(emitted_any)
}

fn match_orientation(hint: (u32, u32), frame: (u32, u32)) -> (u32, u32) {
    if hint.0 == 0 || hint.1 == 0 {
        return frame;
    }
    let hint_portrait = hint.1 > hint.0;
    let frame_portrait = frame.1 > frame.0;
    let (sw, sh) = if hint_portrait == frame_portrait {
        hint
    } else {
        (hint.1, hint.0)
    };
    (sw.max(frame.0), sh.max(frame.1))
}

/// Extracts one complete JPEG frame (`0xFF 0xD8` .. `0xFF 0xD9`) from an
/// `image2pipe` stream without consuming past the EOI boundary, bounded by
/// `MAX_STREAM_JPEG_BYTES`.
pub(crate) fn read_next_jpeg(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut prev = 0u8;
    let mut found_soi = false;
    while !found_soi {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(None);
        }
        let mut consumed = buf.len();
        for (idx, &b) in buf.iter().enumerate() {
            if prev == 0xFF && b == 0xD8 {
                consumed = idx + 1;
                found_soi = true;
                break;
            }
            prev = b;
        }
        reader.consume(consumed);
    }

    let mut frame = Vec::with_capacity(64 * 1024);
    frame.push(0xFF);
    frame.push(0xD8);
    let mut last = 0xD8u8;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(None);
        }
        let mut consumed = buf.len();
        let mut finished = false;
        for (idx, &b) in buf.iter().enumerate() {
            frame.push(b);
            if frame.len() > MAX_STREAM_JPEG_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MJPEG frame exceeds size limit",
                ));
            }
            if last == 0xFF && b == 0xD9 {
                consumed = idx + 1;
                finished = true;
                break;
            }
            last = b;
        }
        reader.consume(consumed);
        if finished {
            return Ok(Some(frame));
        }
    }
}
