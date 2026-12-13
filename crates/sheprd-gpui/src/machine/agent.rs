//! Sheprd Agent: how agents work inside a virtual machine. A guest agent runs
//! in the logged-in graphical session to run commands, capture screenshots,
//! and post input, answering the host over the machine's vsock transport: no
//! network, and nothing outside the virtual machine can reach it.
//!
//! Transport opening and serialization stay behind
//! [`super::vm::exchange_agent`] (implemented by the host backend); framing and
//! request/reply validation run on background threads in pure safe Rust.

mod error;
pub(in crate::machine) mod wire;

pub use error::Error;
pub(crate) use wire::{Exec, Hello, Refusal, Request};

use super::{Name, metadata::GuestOs, remote::frame::Frame, vm};
use base64::Engine as _;
use gpui::{App, AsyncApp, Task};
use sheprd_control_protocol::protocol::tabs::{MACHINE_TYPE_GAP_MS, MACHINE_TYPE_SECONDS};
use std::{
    cell::RefCell,
    collections::HashMap,
    io::{Read, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

thread_local! {
    /// Use PNG until the next probe, or until restart for agents without `frame`.
    static SCREENSHOT_FALLBACK: RefCell<HashMap<Name, Option<Instant>>> = RefCell::default();
}

fn use_screenshot(name: &Name, now: Instant) -> bool {
    SCREENSHOT_FALLBACK.with(|cache| {
        cache
            .borrow()
            .get(name)
            .is_some_and(|retry| retry.is_none_or(|at| now < at))
    })
}

/// Forgets cached `frame`-op fallback for `name`, e.g. when the VM restarts.
pub(crate) fn reset_frame_capability(name: &Name) {
    SCREENSHOT_FALLBACK.with(|cache| {
        cache.borrow_mut().remove(name);
    });
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// How long the guest may take to accept a transport connection.
pub(crate) const CONNECT: Duration = Duration::from_secs(5);
/// How long a reply may take, beyond what the request waits for itself.
const SLACK: Duration = Duration::from_secs(20);
/// The most `exec` hands back of each stream, as `cloud exec` does.
const STDOUT_LIMIT: usize = 64 * 1024;
const STDERR_LIMIT: usize = 32 * 1024;

/// Exchanges one framed JSON request/reply over an already-connected stream.
pub(crate) fn exchange_on(
    stream: impl Read + Write,
    request: &Request,
    auth: Option<&str>,
) -> Result<Vec<u8>> {
    wire::exchange_with_auth(stream, request, auth)
}

/// What the agent in machine `name` reports.
pub(crate) fn hello(name: &Name, cx: &mut App) -> Task<Result<Hello>> {
    let call = call(name, Request::Hello, Duration::ZERO, cx);
    cx.background_executor()
        .spawn(async move { wire::parse(&call.await?) })
}

/// Runs `argv` in machine `name` for at most `timeout`. Each stream comes
/// back cut to its end.
pub(crate) fn exec(
    name: &Name,
    argv: Vec<String>,
    cwd: Option<String>,
    timeout: Duration,
    cx: &mut App,
) -> Task<Result<Exec>> {
    let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
    let request = Request::Exec {
        argv,
        cwd,
        timeout_ms,
    };
    let call = call(name, request, timeout, cx);
    cx.background_executor().spawn(async move {
        let mut exec: Exec = wire::parse(&call.await?)?;
        let (stdout, cut_out) = wire::tail(exec.stdout, STDOUT_LIMIT);
        let (stderr, cut_err) = wire::tail(exec.stderr, STDERR_LIMIT);
        exec.stdout = stdout;
        exec.stderr = stderr;
        exec.truncated |= cut_out || cut_err;
        Ok(exec)
    })
}

/// Writes a PNG of machine `name`'s screen to `path`, and hands back its
/// size in pixels.
pub(crate) fn screenshot(name: &Name, path: PathBuf, cx: &mut App) -> Task<Result<(u32, u32)>> {
    let call = call(name, Request::Screenshot, Duration::ZERO, cx);
    cx.background_executor().spawn(async move {
        let picture: wire::Picture = wire::parse(&call.await?)?;
        let png = base64::engine::general_purpose::STANDARD
            .decode(picture.png)
            .map_err(Error::Picture)?;
        if wire::png_size(&png) != Some((picture.width, picture.height)) {
            return Err(Error::NotPng);
        }
        std::fs::write(&path, png).map_err(|source| Error::Write { path, source })?;
        Ok((picture.width, picture.height))
    })
}

/// Captures a scaled JPEG frame of machine `name`'s screen, or hash-only when
/// unchanged since `since`. Uses the fast guest-side `frame` op when supported
/// and falls back to host-side scaling when the guest cannot encode JPEG.
pub(crate) fn frame(
    name: &Name,
    width: u32,
    quality: u8,
    since: Option<String>,
    cx: &mut App,
) -> Task<Result<Frame>> {
    frame_with(
        name,
        vm::guest_os(name),
        width,
        quality,
        since,
        cx,
        |name, request, cx| call(name, request, Duration::ZERO, cx),
    )
}

fn frame_with(
    name: &Name,
    guest: Option<GuestOs>,
    width: u32,
    quality: u8,
    since: Option<String>,
    cx: &mut App,
    mut send: impl FnMut(&Name, Request, &mut App) -> Task<Result<Vec<u8>>> + 'static,
) -> Task<Result<Frame>> {
    if use_screenshot(name, Instant::now()) {
        let shot = send(name, Request::Screenshot, cx);
        return frame_via_screenshot(shot, width, quality, since, cx);
    }
    let request = Request::Frame {
        width,
        quality,
        since: since.clone(),
    };
    let call_task = send(name, request, cx);
    let name = name.clone();
    let background = cx.background_executor().clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let raw = call_task.await?;
        let parsed = background
            .spawn(async move { parse_frame_reply(&raw) })
            .await;
        let retry = match parsed {
            Err(Error::Refused {
                refusal: Refusal::Invalid,
                ..
            }) => None,
            // Ubuntu's grim can capture PNG but lack JPEG support. Existing
            // Linux agents report only Failed, also used for transient errors.
            // Confirm PNG works before caching and periodically retry JPEG.
            Err(Error::Refused {
                refusal: Refusal::Failed,
                ..
            }) if guest == Some(GuestOs::Linux) => Some(Instant::now() + Duration::from_secs(60)),
            other => return other,
        };
        let fallback = cx.update(|cx| {
            let shot = send(&name, Request::Screenshot, cx);
            frame_via_screenshot(shot, width, quality, since, cx)
        });
        let result = fallback.await;
        if retry.is_none() || result.is_ok() {
            SCREENSHOT_FALLBACK.with(|cache| {
                cache.borrow_mut().insert(name, retry);
            });
        }
        result
    })
}

fn frame_via_screenshot(
    call_task: Task<Result<Vec<u8>>>,
    width: u32,
    quality: u8,
    since: Option<String>,
    cx: &mut App,
) -> Task<Result<Frame>> {
    cx.background_executor().spawn(async move {
        let picture: wire::Picture = wire::parse(&call_task.await?)?;
        let png = base64::engine::general_purpose::STANDARD
            .decode(picture.png)
            .map_err(Error::Picture)?;
        if wire::png_size(&png) != Some((picture.width, picture.height)) {
            return Err(Error::NotPng);
        }
        super::remote::frame::make_with_quality(&png, width, quality, since.as_deref()).map_err(
            |error| Error::Refused {
                refusal: Refusal::Failed,
                message: error.to_string(),
            },
        )
    })
}

fn parse_frame_reply(raw: &[u8]) -> Result<Frame> {
    let reply: wire::FrameReply = wire::parse(raw)?;
    if reply.hash.is_empty()
        || reply.width == 0
        || reply.height == 0
        || reply.width > super::stream::MAX_SCREEN_DIMENSION
        || reply.height > super::stream::MAX_SCREEN_DIMENSION
    {
        return Err(Error::NotPng);
    }
    let jpeg = match reply.jpeg {
        Some(encoded) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(Error::Picture)?;
            if bytes.len() > super::stream::MAX_STREAM_JPEG_BYTES
                || super::stream::validate_jpeg_dimensions(&bytes, (reply.width, reply.height))
                    .is_none()
            {
                return Err(Error::NotPng);
            }
            Some(bytes)
        }
        None => None,
    };
    Ok(Frame {
        hash: reply.hash,
        width: reply.width,
        height: reply.height,
        jpeg,
    })
}

/// Posts a click, text, or a key: whatever has nothing to hand back.
pub(crate) fn post(name: &Name, request: Request, cx: &mut App) -> Task<Result<()>> {
    let wait = posting(&request);
    let call = call(name, request, wait, cx);
    cx.background_executor().spawn(async move {
        let wire::Done {} = wire::parse(&call.await?)?;
        Ok(())
    })
}

/// How long the agent may take to post `request`: its own typing, after
/// any typing already under way, as it posts one request's input at a time.
fn posting(request: &Request) -> Duration {
    let characters = match request {
        Request::Type { text } => text.chars().count(),
        _ => 0,
    };
    let gap = Duration::from_millis(MACHINE_TYPE_GAP_MS);
    gap.saturating_mul(u32::try_from(characters).unwrap_or(u32::MAX))
        + Duration::from_secs(MACHINE_TYPE_SECONDS)
}

/// Sends `request` to the agent in machine `name`, and hands back the reply
/// it read, given `wait` beyond the usual time.
fn call(name: &Name, request: Request, wait: Duration, cx: &mut App) -> Task<Result<Vec<u8>>> {
    vm::exchange_agent(name, wire::PORT, request, wait + SLACK, SLACK, cx)
}

#[cfg(test)]
mod tests;
