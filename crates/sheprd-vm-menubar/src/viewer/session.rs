//! A viewer's broker traffic, kept off the UI thread: one thread streams
//! frames through a read-only watcher lease, another posts input through the
//! human lease the menu bar holds, so a slow frame never delays a click.

use super::{
    HumanLeases,
    picture::{frame_fits, valid_screen_size},
};
use base64::Engine as _;
use sheprd_machine_broker_client::{
    Client,
    agent::{self, Done, Request as AgentRequest},
    protocol::{ErrorCode, LeaseId, Owner, OwnerKind},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// Time between frame requests (about 10 frames per second at most).
const FRAME_INTERVAL: Duration = Duration::from_millis(100);
/// Time between full screenshots, for guest agents too old to send frames.
const SCREENSHOT_INTERVAL: Duration = Duration::from_millis(500);
/// Wait after a failed frame before trying again.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);
/// Watcher lease lifetime, renewed well before it runs out.
const WATCH_TTL_SECONDS: u64 = 60;
const WATCH_RENEW_EVERY: Duration = Duration::from_secs(20);
/// Frame width asked of the guest; it scales down larger screens.
const FRAME_WIDTH: u32 = 1920;
/// A small picture beside a machine's name needs neither.
const PREVIEW_INTERVAL: Duration = Duration::from_secs(2);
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
    /// The last input the guest refused or could not take.
    pub input_error: Option<String>,
    /// When input was dropped because the menu bar holds no human lease.
    pub view_only_hint_at: Option<Instant>,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self {
            generation: 0,
            image: None,
            guest_size: None,
            status: ViewerStatus::Connecting,
            input_error: None,
            view_only_hint_at: None,
        }
    }
}

type Shared = Arc<Mutex<ViewerState>>;

/// One open viewer. Dropping it stops both threads and releases the watcher
/// lease; the human lease stays with the menu bar.
pub struct ViewerSession {
    machine: String,
    leases: HumanLeases,
    shared: Shared,
    stop: Arc<AtomicBool>,
    input: Sender<AgentRequest>,
}

impl ViewerSession {
    /// Starts streaming `machine` from the broker at `socket_path`.
    pub fn open(socket_path: PathBuf, machine: String, leases: HumanLeases) -> Self {
        Self::start(socket_path, machine, leases, FRAME_INTERVAL, FRAME_WIDTH)
    }

    /// Follows `machine` with a small picture every two seconds, and no input.
    pub fn preview(socket_path: PathBuf, machine: String) -> Self {
        Self::start(
            socket_path,
            machine,
            HumanLeases::default(),
            PREVIEW_INTERVAL,
            PREVIEW_WIDTH,
        )
    }

    fn start(
        socket_path: PathBuf,
        machine: String,
        leases: HumanLeases,
        interval: Duration,
        width: u32,
    ) -> Self {
        let shared: Shared = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (input, input_rx) = mpsc::channel();

        let frames = FrameLoop {
            socket_path: socket_path.clone(),
            machine: machine.clone(),
            shared: Arc::clone(&shared),
            stop: Arc::clone(&stop),
            interval,
            width,
        };
        if let Err(error) = thread::Builder::new()
            .name("vm-viewer-frames".into())
            .spawn(move || frames.run())
        {
            set_status(&shared, ViewerStatus::Failed(error.to_string()));
        }

        let sender = InputLoop {
            socket_path,
            machine: machine.clone(),
            leases: leases.clone(),
            shared: Arc::clone(&shared),
            stop: Arc::clone(&stop),
        };
        if let Err(error) = thread::Builder::new()
            .name("vm-viewer-input".into())
            .spawn(move || sender.run(input_rx))
        {
            set_status(&shared, ViewerStatus::Failed(error.to_string()));
        }

        Self {
            machine,
            leases,
            shared,
            stop,
            input,
        }
    }

    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// Whether input reaches the guest: the menu bar holds its human lease.
    pub fn controlling(&self) -> bool {
        self.leases.get(&self.machine).is_some()
    }

    /// A copy of the latest state, without blocking on I/O.
    pub fn state(&self) -> ViewerState {
        self.shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Queues input for the guest. Without a human lease it is dropped and,
    /// for anything but hovering, the window says why.
    pub fn send(&self, request: AgentRequest) {
        if !self.controlling() {
            if matches!(request, AgentRequest::Move { .. }) {
                return;
            }
            self.shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .view_only_hint_at = Some(Instant::now());
            return;
        }
        let _ = self.input.send(request);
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
    interval: Duration,
    width: u32,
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
            let interval = match watch.as_ref() {
                Some(current) if !current.frames => self.interval.max(SCREENSHOT_INTERVAL),
                _ => self.interval,
            };
            let pause = match result {
                Ok(()) => interval.saturating_sub(started.elapsed()),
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
            .agent_frame(&watch.lease, self.width, FRAME_QUALITY, watch.since.clone())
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
                if !frame_fits(&bytes, (frame.width, frame.height), self.width) {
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

struct InputLoop {
    socket_path: PathBuf,
    machine: String,
    leases: HumanLeases,
    shared: Shared,
    stop: Arc<AtomicBool>,
}

impl InputLoop {
    fn run(self, rx: Receiver<AgentRequest>) {
        let mut client: Option<Client> = None;
        while !self.stop.load(Ordering::Acquire) {
            let first = match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(request) => request,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let mut batch = vec![first];
            batch.extend(rx.try_iter());
            deliver(batch, &self.stop, |request| self.post(&mut client, request));
        }
    }

    fn post(&self, client: &mut Option<Client>, request: AgentRequest) {
        let Some(lease) = self.leases.get(&self.machine) else {
            self.shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .view_only_hint_at = Some(Instant::now());
            return;
        };
        if client.is_none() {
            match connect(&self.socket_path) {
                Ok(fresh) => *client = Some(fresh),
                Err(error) => return self.report(Some(error)),
            }
        }
        let Some(connection) = client.as_mut() else {
            return;
        };
        let result = connection
            .agent_raw(&lease, request)
            .and_then(|value| Ok(agent::parse_value::<Done>(value)?));
        match result {
            Ok(_) => self.report(None),
            Err(error) => {
                if error.broker_code().is_none()
                    && !matches!(error, sheprd_machine_broker_client::Error::Agent(_))
                {
                    *client = None;
                }
                self.report(Some(describe(&error)));
            }
        }
    }

    fn report(&self, error: Option<String>) {
        self.shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .input_error = error;
    }
}

/// Posts a batch of queued input in order. Closing the window drops whatever
/// it had not sent yet, even mid-batch: the human lease outlives the window,
/// so late input would still reach the guest.
fn deliver(batch: Vec<AgentRequest>, stop: &AtomicBool, mut post: impl FnMut(AgentRequest)) {
    for request in coalesce(batch) {
        if stop.load(Ordering::Acquire) {
            return;
        }
        post(request);
    }
}

/// Merges queued input so a burst of pointer moves or scroll notches becomes
/// one request each, keeping clicks and keys in order.
pub fn coalesce(batch: Vec<AgentRequest>) -> Vec<AgentRequest> {
    let mut out: Vec<AgentRequest> = Vec::with_capacity(batch.len());
    for request in batch {
        match (out.last_mut(), request) {
            (Some(AgentRequest::Move { x, y }), AgentRequest::Move { x: nx, y: ny }) => {
                *x = nx;
                *y = ny;
            }
            (
                Some(AgentRequest::Scroll {
                    x,
                    y,
                    delta_x,
                    delta_y,
                }),
                AgentRequest::Scroll {
                    x: nx,
                    y: ny,
                    delta_x: dx,
                    delta_y: dy,
                },
            ) if *x == nx && *y == ny => {
                let limit = agent::MAX_MACHINE_SCROLL_DELTA;
                *delta_x = delta_x.saturating_add(dx).clamp(-limit, limit);
                *delta_y = delta_y.saturating_add(dy).clamp(-limit, limit);
            }
            (_, request) => out.push(request),
        }
    }
    out
}

#[cfg(test)]
mod tests;
