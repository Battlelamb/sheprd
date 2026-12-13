//! Remote host desktop display discovery and streaming across Linux
//! (Wayland / X11 with strict same-UID checks), macOS, and Windows.
//!
//! Keeps zero dynamic C library dependencies so Linux musl builds stay static.

#[cfg(target_os = "macos")]
use super::encode_dynamic_jpeg;
#[cfg(target_os = "linux")]
use super::encode_rgb_jpeg;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use super::scrcpy::{self, ChildGuard};
use super::{Error, FrameEmitter, StreamControl, hash_bytes64};
#[cfg(any(target_os = "linux", test))]
use sheprd_chat_protocol::screen::MAX_SCREEN_DIMENSION;
use sheprd_chat_protocol::screen::{
    DisplayDescriptor, DisplayKind, StreamSpec, jpeg_sof_dimensions,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;
use std::{io::Write, sync::Arc};

#[cfg(any(target_os = "linux", target_os = "macos"))]
const IDLE_MIN_DELAY: Duration = Duration::from_millis(120);
#[cfg(any(target_os = "linux", target_os = "macos"))]
const IDLE_MAX_DELAY: Duration = Duration::from_secs(1);

/// Lists streamable desktop displays owned by the current user on this host.
pub(crate) fn list_displays() -> Vec<DisplayDescriptor> {
    #[cfg(target_os = "linux")]
    {
        linux::list()
    }
    #[cfg(target_os = "macos")]
    {
        macos::list()
    }
    #[cfg(target_os = "windows")]
    {
        windows::list()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

/// Streams this host's desktop display as `SHFM` frames until `control.is_stopped()`.
pub(crate) fn stream_host<W: Write>(
    display_id: Option<&str>,
    control: Arc<StreamControl>,
    emitter: &mut FrameEmitter<W>,
) -> Result<(), Error> {
    #[cfg(target_os = "linux")]
    {
        linux::stream(display_id, control, emitter)
    }
    #[cfg(target_os = "macos")]
    {
        macos::stream(display_id, control, emitter)
    }
    #[cfg(target_os = "windows")]
    {
        windows::stream(display_id, control, emitter)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (display_id, control, emitter);
        Err(Error::refusal(
            "no_display",
            "host display streaming is not supported on this platform",
        ))
    }
}

/// Captures a single scaled JPEG frame from this host's desktop display.
pub(crate) fn capture_single_frame(
    display_id: Option<&str>,
    spec: StreamSpec,
) -> Result<(u32, u32, u64, Vec<u8>), Error> {
    #[cfg(target_os = "linux")]
    {
        linux::single_frame(display_id, spec)
    }
    #[cfg(target_os = "macos")]
    {
        macos::single_frame(display_id, spec)
    }
    #[cfg(target_os = "windows")]
    {
        windows::single_frame(display_id, spec)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (display_id, spec);
        Err(Error::refusal(
            "no_display",
            "host display capture is not supported on this platform",
        ))
    }
}

/// Parses binary Netpbm `P6` (raw RGB) emitted by `grim -t ppm -` without
/// PNG compression overhead.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_ppm_p6(raw: &[u8]) -> Result<(u32, u32, Vec<u8>), Error> {
    if !raw.starts_with(b"P6") {
        return Err(Error::Decode("expected P6 PPM header".into()));
    }
    let mut i = 2usize;
    let mut tokens = Vec::with_capacity(3);
    while tokens.len() < 3 && i < raw.len() {
        while i < raw.len() && raw[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < raw.len() && raw[i] == b'#' {
            while i < raw.len() && raw[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < raw.len() && !raw[i].is_ascii_whitespace() && raw[i] != b'#' {
            i += 1;
        }
        if start == i {
            break;
        }
        let token = std::str::from_utf8(&raw[start..i])
            .map_err(|_| Error::Decode("invalid PPM header encoding".into()))?;
        tokens.push(token);
    }
    if tokens.len() != 3 {
        return Err(Error::Decode("incomplete PPM header".into()));
    }
    let width: u32 = tokens[0]
        .parse()
        .map_err(|_| Error::Decode("invalid PPM width".into()))?;
    let height: u32 = tokens[1]
        .parse()
        .map_err(|_| Error::Decode("invalid PPM height".into()))?;
    let maxval: u32 = tokens[2]
        .parse()
        .map_err(|_| Error::Decode("invalid PPM maxval".into()))?;
    if maxval != 255
        || width == 0
        || height == 0
        || width > MAX_SCREEN_DIMENSION
        || height > MAX_SCREEN_DIMENSION
    {
        return Err(Error::Decode("unsupported PPM dimensions or depth".into()));
    }
    // Exactly one whitespace delimiter follows maxval before raw RGB bytes.
    if i >= raw.len() || !raw[i].is_ascii_whitespace() {
        return Err(Error::Decode("missing PPM pixel delimiter".into()));
    }
    i += 1;
    let expected = usize::try_from(u64::from(width) * u64::from(height) * 3)
        .map_err(|_| Error::Decode("PPM size overflow".into()))?;
    if raw.len() < i + expected {
        return Err(Error::Decode("truncated PPM pixel payload".into()));
    }
    Ok((width, height, raw[i..i + expected].to_vec()))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{env, fs, os::unix::fs::MetadataExt as _, path::Path, process::Stdio};

    fn current_uid() -> u32 {
        rustix::process::getuid().as_raw()
    }

    fn owned_by_me(path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|meta| meta.uid() == current_uid())
    }

    fn find_wayland_socket() -> Option<(String, String)> {
        let runtime_dir = env::var("XDG_RUNTIME_DIR")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("/run/user/{}", current_uid()));
        let rt_path = Path::new(&runtime_dir);
        if !owned_by_me(rt_path) {
            return None;
        }
        if let Ok(explicit) = env::var("WAYLAND_DISPLAY")
            && !explicit.is_empty()
            && !explicit.contains('/')
            && owned_by_me(&rt_path.join(&explicit))
        {
            return Some((runtime_dir, explicit));
        }
        let entries = fs::read_dir(rt_path).ok()?;
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("wayland-")
                    && !name.ends_with(".lock")
                    && owned_by_me(&entry.path())
                {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        names.sort();
        names.into_iter().next().map(|sock| (runtime_dir, sock))
    }

    fn find_x11_display() -> Option<String> {
        if let Ok(explicit) = env::var("DISPLAY")
            && let Some(num) = explicit.strip_prefix(':').and_then(|s| s.split('.').next())
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && owned_by_me(Path::new(&format!("/tmp/.X11-unix/X{num}")))
        {
            return Some(explicit);
        }
        let entries = fs::read_dir("/tmp/.X11-unix").ok()?;
        let mut nums: Vec<u32> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let num = name.strip_prefix('X')?.parse::<u32>().ok()?;
                owned_by_me(&entry.path()).then_some(num)
            })
            .collect();
        nums.sort();
        nums.into_iter().next().map(|n| format!(":{n}"))
    }

    pub(super) fn list() -> Vec<DisplayDescriptor> {
        let mut out = Vec::new();
        if let Some((_, sock)) = find_wayland_socket() {
            out.push(DisplayDescriptor {
                id: "host".into(),
                kind: DisplayKind::HostDisplay,
                label: format!("Host Display ({sock})"),
                state: "ready".into(),
                online: true,
                serial: None,
                model: Some("Wayland".into()),
                transport: None,
                width: None,
                height: None,
            });
            return out;
        }
        if let Some(disp) = find_x11_display() {
            out.push(DisplayDescriptor {
                id: "host".into(),
                kind: DisplayKind::HostDisplay,
                label: format!("Host Display ({disp})"),
                state: "ready".into(),
                online: true,
                serial: None,
                model: Some("X11".into()),
                transport: None,
                width: None,
                height: None,
            });
        }
        out
    }

    fn capture_grim(
        runtime_dir: &str,
        wayland_display: &str,
    ) -> Result<(u32, u32, Vec<u8>), Error> {
        let grim = scrcpy::find_in_path("grim")
            .ok_or_else(|| Error::refusal("no_display", "install `grim` for Wayland capture"))?;
        let out = sheprd_client::new_command(&grim)
            .args(["-t", "ppm", "-"])
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .env("WAYLAND_DISPLAY", wayland_display)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(Error::refusal(
                "permission_required",
                "Wayland compositor refused screencopy capture",
            ));
        }
        parse_ppm_p6(&out.stdout)
    }

    pub(super) fn single_frame(
        _display_id: Option<&str>,
        spec: StreamSpec,
    ) -> Result<(u32, u32, u64, Vec<u8>), Error> {
        if let Some((rt, sock)) = find_wayland_socket() {
            let (w, h, rgb) = capture_grim(&rt, &sock)?;
            let hash = hash_bytes64(w, h, &rgb);
            let jpeg = encode_rgb_jpeg(w, h, rgb, spec)?;
            return Ok((w, h, hash, jpeg));
        }
        if let Some(disp) = find_x11_display()
            && let Some(ffmpeg) = scrcpy::find_ffmpeg()
        {
            let q = scrcpy::quality_to_ffmpeg_q(spec.quality).to_string();
            let max_dim = spec.width.clamp(160, 2560);
            let vf = format!(
                "scale='if(gte(iw,ih),min({max_dim},iw),-2)':'if(gte(iw,ih),-2,min({max_dim},ih))'"
            );
            let out = sheprd_client::new_command(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    "x11grab",
                    "-i",
                    &disp,
                    "-vframes",
                    "1",
                    "-vf",
                    &vf,
                    "-f",
                    "image2pipe",
                    "-vcodec",
                    "mjpeg",
                    "-q:v",
                    &q,
                    "pipe:1",
                ])
                .env("DISPLAY", &disp)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()?;
            if out.status.success()
                && let Some((w, h)) = jpeg_sof_dimensions(&out.stdout)
            {
                let hash = hash_bytes64(w, h, &out.stdout);
                return Ok((w, h, hash, out.stdout));
            }
        }
        Err(Error::refusal(
            "no_display",
            "no active Wayland or X11 display owned by this user",
        ))
    }

    pub(super) fn stream<W: Write>(
        _display_id: Option<&str>,
        control: Arc<StreamControl>,
        emitter: &mut FrameEmitter<W>,
    ) -> Result<(), Error> {
        if let Some((rt, sock)) = find_wayland_socket()
            && scrcpy::find_in_path("grim").is_some()
        {
            let mut last_hash: Option<u64> = None;
            let mut last_spec = control.spec();
            let mut delay = IDLE_MIN_DELAY;
            while !control.is_stopped() {
                let gen_before = control.generation();
                let spec = control.spec();
                let spec_changed = spec != last_spec;
                let (w, h, rgb) = capture_grim(&rt, &sock)?;
                if !emitter.handshake_sent() {
                    emitter.send_handshake(w, h, "wayland-grim")?;
                }
                let hash = hash_bytes64(w, h, &rgb);
                if last_hash == Some(hash) && !spec_changed {
                    emitter.maybe_heartbeat()?;
                    delay = (delay * 2).min(IDLE_MAX_DELAY);
                } else {
                    let jpeg = encode_rgb_jpeg(w, h, rgb, spec)?;
                    emitter.emit_jpeg(w, h, hash, &jpeg, spec_changed)?;
                    last_hash = Some(hash);
                    last_spec = spec;
                    delay = Duration::from_millis(1_000 / u64::from(spec.max_fps.max(1)))
                        .max(IDLE_MIN_DELAY);
                }
                if control.wait(gen_before, delay) {
                    delay = IDLE_MIN_DELAY;
                }
            }
            return Ok(());
        }

        if let Some(disp) = find_x11_display() {
            let Some(ffmpeg) = scrcpy::find_ffmpeg() else {
                return Err(Error::refusal(
                    "no_display",
                    "install `ffmpeg` for X11 live display streaming",
                ));
            };
            while !control.is_stopped() {
                let gen_start = control.generation();
                let spec = control.spec();
                let q = scrcpy::quality_to_ffmpeg_q(spec.quality).to_string();
                let max_dim = spec.width.clamp(160, 2560);
                let fps = spec.max_fps.clamp(1, 60).to_string();
                let vf = format!(
                    "mpdecimate=hi=64*4:lo=64*2:frac=0.05,\
                     scale='if(gte(iw,ih),min({max_dim},iw),-2)':'if(gte(iw,ih),-2,min({max_dim},ih))'"
                );
                let mut ff = ChildGuard::new(
                    sheprd_client::new_command(&ffmpeg)
                        .args([
                            "-hide_banner",
                            "-loglevel",
                            "error",
                            "-f",
                            "x11grab",
                            "-framerate",
                            &fps,
                            "-i",
                            &disp,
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
                        .env("DISPLAY", &disp)
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()?,
                );
                let Some(out) = ff.as_mut().and_then(|c| c.stdout.take()) else {
                    return Err(Error::Decode("missing x11grab stdout".into()));
                };
                let got = scrcpy::read_mjpeg_pipe(
                    out,
                    (0, 0),
                    "x11grab",
                    control.clone(),
                    gen_start,
                    None,
                    emitter,
                )?;
                ff.kill_and_wait();
                if !got && control.generation() == gen_start {
                    return Err(Error::refusal(
                        "no_display",
                        format!("could not capture X11 display {disp}"),
                    ));
                }
            }
            return Ok(());
        }

        Err(Error::refusal(
            "no_display",
            "no active Wayland or X11 display on this host",
        ))
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::process::Stdio;

    pub(super) fn list() -> Vec<DisplayDescriptor> {
        vec![DisplayDescriptor {
            id: "host".into(),
            kind: DisplayKind::HostDisplay,
            label: "Mac Display".into(),
            state: "ready".into(),
            online: true,
            serial: None,
            model: Some("macOS".into()),
            transport: None,
            width: None,
            height: None,
        }]
    }

    struct TempCaptureFile(std::path::PathBuf);

    impl TempCaptureFile {
        fn create() -> std::io::Result<Self> {
            use std::{
                fs::OpenOptions,
                os::unix::fs::OpenOptionsExt as _,
                sync::atomic::{AtomicU64, Ordering},
            };
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir();
            let pid = std::process::id();
            for _ in 0..16 {
                let n = SEQ.fetch_add(1, Ordering::Relaxed);
                let path = dir.join(format!("sheprd-disp-{pid}-{n}.jpg"));
                match OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&path)
                {
                    Ok(_) => return Ok(Self(path)),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                }
            }
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "could not allocate temporary capture file",
            ))
        }
    }

    impl Drop for TempCaptureFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn capture_screencapture(
        display_id: Option<&str>,
        spec: StreamSpec,
    ) -> Result<(u32, u32, u64, Vec<u8>), Error> {
        // macOS `screencapture` writes to a file path (passing `-` creates a file
        // literally named `-` instead of writing JPEG bytes to stdout).
        let tmp = TempCaptureFile::create()?;
        let mut cmd = sheprd_client::new_command("/usr/sbin/screencapture");
        cmd.args(["-x", "-t", "jpg"]);
        if let Some(id) = display_id
            && id.bytes().all(|b| b.is_ascii_digit())
            && !id.is_empty()
        {
            cmd.args(["-D", id]);
        }
        let status = cmd
            .arg(&tmp.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        let raw = std::fs::read(&tmp.0).unwrap_or_default();
        if !status.success() || raw.len() < 4 {
            return Err(Error::refusal(
                "permission_required",
                "Grant Screen Recording permission in System Settings > Privacy & Security on this Mac",
            ));
        }
        let Some((screen_w, screen_h)) = jpeg_sof_dimensions(&raw) else {
            return Err(Error::Decode("invalid JPEG from screencapture".into()));
        };
        let hash = hash_bytes64(screen_w, screen_h, &raw);
        let (target_w, target_h) = spec.scaled_dimensions(screen_w, screen_h);
        if target_w == screen_w && target_h == screen_h && spec.quality >= 80 {
            return Ok((screen_w, screen_h, hash, raw));
        }
        let img = image::load_from_memory_with_format(&raw, image::ImageFormat::Jpeg)
            .map_err(|e| Error::Decode(e.to_string()))?;
        let jpeg = encode_dynamic_jpeg(img, screen_w, screen_h, spec)?;
        Ok((screen_w, screen_h, hash, jpeg))
    }

    pub(super) fn single_frame(
        display_id: Option<&str>,
        spec: StreamSpec,
    ) -> Result<(u32, u32, u64, Vec<u8>), Error> {
        capture_screencapture(display_id, spec)
    }

    pub(super) fn stream<W: Write>(
        display_id: Option<&str>,
        control: Arc<StreamControl>,
        emitter: &mut FrameEmitter<W>,
    ) -> Result<(), Error> {
        let mut last_hash: Option<u64> = None;
        let mut last_spec = control.spec();
        let mut delay = IDLE_MIN_DELAY;
        while !control.is_stopped() {
            let gen_before = control.generation();
            let spec = control.spec();
            let spec_changed = spec != last_spec;
            let (w, h, hash, jpeg) = capture_screencapture(display_id, spec)?;
            if !emitter.handshake_sent() {
                emitter.send_handshake(w, h, "macos-screencapture")?;
            }
            if last_hash == Some(hash) && !spec_changed {
                emitter.maybe_heartbeat()?;
                delay = (delay * 2).min(IDLE_MAX_DELAY);
            } else {
                emitter.emit_jpeg(w, h, hash, &jpeg, spec_changed)?;
                last_hash = Some(hash);
                last_spec = spec;
                delay = Duration::from_millis(1_000 / u64::from(spec.max_fps.max(1)))
                    .max(IDLE_MIN_DELAY);
            }
            if control.wait(gen_before, delay) {
                delay = IDLE_MIN_DELAY;
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::{env, process::Stdio};

    fn has_interactive_session() -> bool {
        env::var("SESSIONNAME").is_ok_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("services"))
    }

    pub(super) fn list() -> Vec<DisplayDescriptor> {
        if !has_interactive_session() {
            return Vec::new();
        }
        vec![DisplayDescriptor {
            id: "host".into(),
            kind: DisplayKind::HostDisplay,
            label: "Windows Display".into(),
            state: "ready".into(),
            online: true,
            serial: None,
            model: Some("Windows".into()),
            transport: None,
            width: None,
            height: None,
        }]
    }

    pub(super) fn single_frame(
        _display_id: Option<&str>,
        spec: StreamSpec,
    ) -> Result<(u32, u32, u64, Vec<u8>), Error> {
        if !has_interactive_session() {
            return Err(Error::refusal(
                "no_display",
                "SSH Session 0 cannot capture the interactive desktop; ADB Android devices still stream normally",
            ));
        }
        let Some(ffmpeg) = scrcpy::find_ffmpeg() else {
            return Err(Error::refusal(
                "no_display",
                "install `ffmpeg` for Windows host display capture",
            ));
        };
        let q = scrcpy::quality_to_ffmpeg_q(spec.quality).to_string();
        let max_dim = spec.width.clamp(160, 2560);
        let vf = format!(
            "scale='if(gte(iw,ih),min({max_dim},iw),-2)':'if(gte(iw,ih),-2,min({max_dim},ih))'"
        );
        let out = sheprd_client::new_command(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "gdigrab",
                "-i",
                "desktop",
                "-vframes",
                "1",
                "-vf",
                &vf,
                "-f",
                "image2pipe",
                "-vcodec",
                "mjpeg",
                "-q:v",
                &q,
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()?;
        if out.status.success()
            && let Some((w, h)) = jpeg_sof_dimensions(&out.stdout)
        {
            let hash = hash_bytes64(w, h, &out.stdout);
            return Ok((w, h, hash, out.stdout));
        }
        Err(Error::refusal(
            "no_display",
            "could not capture Windows desktop",
        ))
    }

    pub(super) fn stream<W: Write>(
        _display_id: Option<&str>,
        control: Arc<StreamControl>,
        emitter: &mut FrameEmitter<W>,
    ) -> Result<(), Error> {
        if !has_interactive_session() {
            return Err(Error::refusal(
                "no_display",
                "SSH Session 0 cannot capture the interactive desktop; ADB Android devices still stream normally",
            ));
        }
        let Some(ffmpeg) = scrcpy::find_ffmpeg() else {
            return Err(Error::refusal(
                "no_display",
                "install `ffmpeg` for Windows host display streaming",
            ));
        };
        while !control.is_stopped() {
            let gen_start = control.generation();
            let spec = control.spec();
            let q = scrcpy::quality_to_ffmpeg_q(spec.quality).to_string();
            let max_dim = spec.width.clamp(160, 2560);
            let fps = spec.max_fps.clamp(1, 60).to_string();
            let vf = format!(
                "mpdecimate=hi=64*4:lo=64*2:frac=0.05,\
                 scale='if(gte(iw,ih),min({max_dim},iw),-2)':'if(gte(iw,ih),-2,min({max_dim},ih))'"
            );
            let mut ff = ChildGuard::new(
                sheprd_client::new_command(&ffmpeg)
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-f",
                        "gdigrab",
                        "-framerate",
                        &fps,
                        "-i",
                        "desktop",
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
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()?,
            );
            let Some(out) = ff.as_mut().and_then(|c| c.stdout.take()) else {
                return Err(Error::Decode("missing gdigrab stdout".into()));
            };
            let got = scrcpy::read_mjpeg_pipe(
                out,
                (0, 0),
                "windows-gdigrab",
                control.clone(),
                gen_start,
                None,
                emitter,
            )?;
            ff.kill_and_wait();
            if !got && control.generation() == gen_start {
                return Err(Error::refusal(
                    "no_display",
                    "could not capture Windows desktop",
                ));
            }
        }
        Ok(())
    }
}
