//! A small picture's broker traffic, kept off the UI thread: one thread streams
//! frames through a read-only watcher lease.

use super::picture::{frame_fits, valid_screen_size};
use base64::Engine as _;
use sheprd_machine_broker_client::{
    Client, agent,
    protocol::{ErrorCode, LeaseId, Owner, OwnerKind},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Wait after a failed frame before trying again.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);
/// Watcher lease lifetime, renewed well before it runs out.
const WATCH_TTL_SECONDS: u64 = 60;
const WATCH_RENEW_EVERY: Duration = Duration::from_secs(20);
/// Time between frames.
const PREVIEW_INTERVAL: Duration = Duration::from_secs(2);
/// Frame width asked of the guest; it scales down larger screens.
const PREVIEW_WIDTH: u32 = 640;
const FRAME_QUALITY: u8 = 70;
/// Broker socket timeouts, so a stalled broker cannot wedge a viewer thread.
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// What the window shows besides the picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerStatus {
    Connecting,
    Live,
    Failed(String),
}

/// State shared between a viewer's threads and its window.
#[derive(Clone, Debug)]
pub struct ViewerState {
    /// Bumped each time `image` changes.
    pub generation: u64,
    /// The latest screen as an encoded JPEG or PNG.
    pub image: Option<Arc<[u8]>>,
    /// The guest's screen in pixels, the space input coordinates use.
    pub guest_size: Option<(u32, u32)>,
    pub status: ViewerStatus,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self {
            generation: 0,
            image: None,
            guest_size: None,
            status: ViewerStatus::Connecting,
        }
    }
}

type Shared = Arc<Mutex<ViewerState>>;

/// One picture that is kept up. Dropping it stops the thread and releases the
/// watcher lease.
pub struct ViewerSession {
    shared: Shared,
    stop: Arc<AtomicBool>,
}

impl ViewerSession {
    /// Follows `machine` with a small picture every two seconds.
    pub fn preview(socket_path: PathBuf, machine: String) -> Self {
        let shared: Shared = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let frames = FrameLoop {
            socket_path,
            machine,
            shared: Arc::clone(&shared),
            stop: Arc::clone(&stop),
        };
        if let Err(error) = thread::Builder::new()
            .name("vm-viewer-frames".into())
            .spawn(move || frames.run())
        {
            set_status(&shared, ViewerStatus::Failed(error.to_string()));
        }
        Self { shared, stop }
    }

    /// A copy of the latest state, without blocking on I/O.
    pub fn state(&self) -> ViewerState {
        self.shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for ViewerSession {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn viewer_owner() -> Option<Owner> {
    Owner::new(
        "vm-menubar-viewer",
        "macOS Menu Bar Viewer",
        OwnerKind::Human,
    )
    .ok()
}

fn set_status(shared: &Shared, status: ViewerStatus) {
    shared.lock().unwrap_or_else(PoisonError::into_inner).status = status;
}

fn connect(socket_path: &PathBuf) -> Result<Client, String> {
    let mut client = Client::connect(socket_path).map_err(|error| error.to_string())?;
    client
        .set_timeouts(IO_TIMEOUT, IO_TIMEOUT)
        .map_err(|error| error.to_string())?;
    Ok(client)
}

/// Sleeps up to `duration`, returning early (with `true`) once stopped.
fn sleep_unless_stopped(stop: &AtomicBool, duration: Duration) -> bool {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Acquire) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        thread::sleep(left.min(Duration::from_millis(50)));
    }
    true
}

struct FrameLoop {
    socket_path: PathBuf,
    machine: String,
    shared: Shared,
    stop: Arc<AtomicBool>,
}

struct Watch {
    client: Client,
    lease: LeaseId,
    renewed_at: Instant,
    since: Option<String>,
    /// Whether the guest agent knows `frame`; older ones only take
    /// `screenshot`.
    frames: bool,
}

impl FrameLoop {
    fn run(self) {
        let mut watch: Option<Watch> = None;
        while !self.stop.load(Ordering::Acquire) {
            let started = Instant::now();
            let result = match watch.as_mut() {
                Some(current) => self.next_frame(current),
                None => self.open_watch().map(|fresh| {
                    watch = Some(fresh);
                }),
            };
            let pause = match result {
                Ok(()) => PREVIEW_INTERVAL.saturating_sub(started.elapsed()),
                Err(FrameError {
                    message, rewatch, ..
                }) => {
                    set_status(&self.shared, ViewerStatus::Failed(message));
                    if rewatch && let Some(old) = watch.take() {
                        release(old);
                    }
                    RETRY_INTERVAL
                }
            };
            if sleep_unless_stopped(&self.stop, pause) {
                break;
            }
        }
        if let Some(current) = watch {
            release(current);
        }
    }

    fn open_watch(&self) -> Result<Watch, FrameError> {
        let owner = viewer_owner().ok_or_else(|| FrameError::rewatch("invalid viewer owner"))?;
        let mut client = connect(&self.socket_path).map_err(FrameError::rewatch)?;
        let lease = client
            .watch(self.machine.clone(), owner, Some(WATCH_TTL_SECONDS))
            .map_err(|error| FrameError::rewatch(error.to_string()))?;
        Ok(Watch {
            client,
            lease: lease.lease_id,
            renewed_at: Instant::now(),
            since: None,
            frames: true,
        })
    }

    fn next_frame(&self, watch: &mut Watch) -> Result<(), FrameError> {
        if watch.renewed_at.elapsed() >= WATCH_RENEW_EVERY {
            watch
                .client
                .renew(&watch.lease, Some(WATCH_TTL_SECONDS))
                .map_err(FrameError::from_client)?;
            watch.renewed_at = Instant::now();
        }
        if watch.frames {
            match self.frame(watch) {
                Err(FrameError {
                    unknown_op: true, ..
                }) => watch.frames = false,
                other => return other,
            }
        }
        self.screenshot(watch)
    }

    fn frame(&self, watch: &mut Watch) -> Result<(), FrameError> {
        let frame = watch
            .client
            .agent_frame(
                &watch.lease,
                PREVIEW_WIDTH,
                FRAME_QUALITY,
                watch.since.clone(),
            )
            .map_err(FrameError::from_client)?;
        if !valid_screen_size(frame.width, frame.height) {
            return Err(FrameError::retry("guest sent an impossible screen size"));
        }
        let jpeg = match frame.jpeg {
            Some(encoded) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|error| FrameError::retry(format!("bad frame: {error}")))?;
                // AppKit decodes whatever format and size the bytes declare.
                if !frame_fits(&bytes, (frame.width, frame.height), PREVIEW_WIDTH) {
                    return Err(FrameError::retry(
                        "guest sent a frame that is not a JPEG of its screen",
                    ));
                }
                Some(bytes)
            }
            None => None,
        };
        watch.since = Some(frame.hash);
        self.show((frame.width, frame.height), jpeg);
        Ok(())
    }

    fn screenshot(&self, watch: &mut Watch) -> Result<(), FrameError> {
        let picture = watch
            .client
            .agent_screenshot(&watch.lease)
            .map_err(FrameError::from_client)?;
        // Checks the PNG signature and that its header matches the declared
        // size, so only a PNG reaches AppKit's decoder, at a bounded size.
        let png = picture
            .decode_png()
            .map_err(|error| FrameError::retry(error.to_string()))?;
        if !valid_screen_size(picture.width, picture.height) {
            return Err(FrameError::retry("guest sent an impossible screen size"));
        }
        let unchanged = self
            .shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .image
            .as_deref()
            .is_some_and(|shown| shown == png.as_slice());
        self.show((picture.width, picture.height), (!unchanged).then_some(png));
        Ok(())
    }

    /// Publishes the guest's size and, when it changed, its new picture.
    fn show(&self, guest_size: (u32, u32), image: Option<Vec<u8>>) {
        let mut state = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        state.guest_size = Some(guest_size);
        state.status = ViewerStatus::Live;
        if let Some(image) = image {
            state.image = Some(Arc::from(image));
            state.generation = state.generation.wrapping_add(1);
        }
    }
}

fn release(mut watch: Watch) {
    let _ = watch.client.release(&watch.lease);
}

struct FrameError {
    message: String,
    /// The lease or connection is gone, so a new watch is needed.
    rewatch: bool,
    /// The guest agent does not know the operation.
    unknown_op: bool,
}

impl FrameError {
    fn rewatch(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            rewatch: true,
            unknown_op: false,
        }
    }

    fn retry(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            rewatch: false,
            unknown_op: false,
        }
    }

    fn from_client(error: sheprd_machine_broker_client::Error) -> Self {
        let rewatch = match error.broker_code() {
            Some(ErrorCode::LeaseExpired | ErrorCode::NotFound | ErrorCode::Preempted) => true,
            Some(_) => false,
            // I/O and framing failures leave the connection unusable.
            None => !matches!(error, sheprd_machine_broker_client::Error::Agent(_)),
        };
        Self {
            unknown_op: is_unknown_op(&error),
            message: describe(&error),
            rewatch,
        }
    }
}

/// Whether the guest agent refused an operation it does not know, as agents
/// from before `frame` existed do.
fn is_unknown_op(error: &sheprd_machine_broker_client::Error) -> bool {
    matches!(
        error,
        sheprd_machine_broker_client::Error::Agent(agent::Error::Refused {
            refusal: agent::Refusal::Invalid | agent::Refusal::Unsupported,
            ..
        })
    )
}

/// A short reason for the window title.
fn describe(error: &sheprd_machine_broker_client::Error) -> String {
    match error.broker_code() {
        Some(ErrorCode::MachineNotRunning) => "VM is not running".to_owned(),
        Some(ErrorCode::AgentUnreachable) => "waiting for Sheprd Agent in the guest".to_owned(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests;
