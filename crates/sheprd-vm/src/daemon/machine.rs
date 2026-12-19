//! One machine, from its start to its end. Each change that takes several
//! steps, such as a save, runs to its end here, whatever becomes of the app
//! that asked for it.
#![allow(unsafe_code)]

use super::{changed, input, next_revision, screen::Screen, session};
use crate::{
    Error, Result,
    configuration::{self, DISPLAY_PPI, description, file_url},
    protocol::{self, Event, Guest, Input, Spec, State},
    xpc,
};
use block2::RcBlock;
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_foundation::CGSize;
use objc2_foundation::NSError;
use objc2_virtualization::{
    VZMacGraphicsDisplayConfiguration, VZVirtioSocketConnection, VZVirtioSocketDevice,
    VZVirtualMachine, VZVirtualMachineDelegate,
};
use std::{
    cell::{Cell, RefCell},
    fs,
    io::ErrorKind,
    os::fd::{BorrowedFd, OwnedFd},
    path::Path,
    ptr::NonNull,
    rc::{Rc, Weak},
    time::Duration,
};

type Outcome = Result<(), String>;

/// A tab that is being resized asks for many sizes; the guest gets the last.
const RESIZE_DELAY: Duration = Duration::from_millis(200);
/// macOS encrypts a saved state with a key it keeps from everyone while the
/// screen is locked.
const LOCKED: &str = "This Mac is locked, and macOS resumes a suspended machine only once it is unlocked. The machine stays suspended";
/// What a screen that is not a Retina one shows, so text keeps its size.
const PLAIN_PPI: isize = DISPLAY_PPI / 2;

define_class!(
    /// Hears a machine stop without being asked: the guest shut itself down,
    /// or the machine failed.
    // SAFETY: NSObject may be subclassed on the main thread, which
    // `MainThreadOnly` holds every use to, and `Watcher` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdVmWatcher"]
    #[ivars = Weak<Machine>]
    struct Watcher;

    unsafe impl NSObjectProtocol for Watcher {}

    unsafe impl VZVirtualMachineDelegate for Watcher {
        #[unsafe(method(guestDidStopVirtualMachine:))]
        fn guest_did_stop(&self, _: &VZVirtualMachine) {
            self.ended(State::Stopped);
        }

        #[unsafe(method(virtualMachine:didStopWithError:))]
        fn did_stop(&self, _: &VZVirtualMachine, error: &NSError) {
            self.ended(State::Failed {
                message: description(error),
            });
        }
    }
);

impl Watcher {
    fn new(machine: Weak<Machine>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(machine);
        // SAFETY: NSObject's initializer, on an instance with its ivars set.
        unsafe { msg_send![super(this), init] }
    }

    fn ended(&self, state: State) {
        if let Some(machine) = self.ivars().upgrade() {
            machine.set(state);
        }
    }
}

#[derive(Clone, Copy)]
struct Size {
    width: u16,
    height: u16,
    retina: bool,
}

pub(super) struct Machine {
    spec: Spec,
    vm: Retained<VZVirtualMachine>,
    /// The machine holds its delegate weakly.
    watcher: RefCell<Option<Retained<Watcher>>>,
    state: RefCell<State>,
    /// When it took that state, among the changes to all machines.
    revision: Cell<u64>,
    screen: RefCell<Option<Screen>>,
    /// The size last asked for, until the guest is given it.
    resizing: Cell<Option<Size>>,
}

impl Machine {
    /// Makes the machine `spec` describes, on its way up but not started.
    pub(super) fn new(spec: Spec) -> Result<Rc<Self>> {
        let mtm = MainThreadMarker::new().ok_or(Error::Unsupported)?;
        // SAFETY: a class property.
        if !unsafe { VZVirtualMachine::isSupported() } {
            return Err(Error::Unsupported);
        }
        let configuration = configuration::build(&spec)?;
        // SAFETY: on the main thread, so the machine's queue is the main
        // queue, which Apple's view requires. The configuration was validated.
        let vm = unsafe {
            VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &configuration)
        };
        let this = Rc::new(Self {
            spec,
            vm,
            watcher: RefCell::default(),
            state: RefCell::new(State::Starting),
            revision: Cell::new(next_revision()),
            screen: RefCell::default(),
            resizing: Cell::default(),
        });
        let watcher = Watcher::new(Rc::downgrade(&this), mtm);
        // SAFETY: on the machine's queue; `this` keeps the delegate.
        unsafe {
            this.vm
                .setDelegate(Some(ProtocolObject::from_ref(&*watcher)));
        }
        this.watcher.replace(Some(watcher));
        Ok(this)
    }

    pub(super) fn name(&self) -> &str {
        &self.spec.name
    }

    pub(super) fn state(&self) -> State {
        self.state.borrow().clone()
    }

    pub(super) fn saves(&self) -> bool {
        self.spec.state_file.is_some()
    }

    pub(super) fn describe(&self) -> protocol::Machine {
        protocol::Machine {
            name: self.spec.name.clone(),
            guest: self.spec.guest(),
            fit: self.spec.fit,
            revision: self.revision.get(),
            state: self.state(),
        }
    }

    /// Records what it does now. A machine that ended stays ended: its
    /// delegate and the answer to a stop may both say so.
    fn set(self: &Rc<Self>, state: State) {
        {
            let mut now = self.state.borrow_mut();
            if !now.is_live() || *now == state {
                return;
            }
            *now = state;
            self.revision.set(next_revision());
        }
        changed(self);
    }

    fn fail(self: &Rc<Self>, message: String, done: impl FnOnce(Outcome)) {
        self.set(State::Failed {
            message: message.clone(),
        });
        done(Err(message));
    }

    /// Boots it, or resumes it from its saved state.
    pub(super) fn start(self: &Rc<Self>, done: impl FnOnce(Outcome) + 'static) {
        match self.spec.state_file.clone().filter(|_| self.spec.resume) {
            Some(state) => self.restore(state, done),
            None => self.boot(done),
        }
    }

    fn boot(self: &Rc<Self>, done: impl FnOnce(Outcome) + 'static) {
        let this = self.clone();
        let block = once(move |error| this.started(error, done));
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.vm.startWithCompletionHandler(&block) };
    }

    fn started(self: &Rc<Self>, error: Option<String>, done: impl FnOnce(Outcome)) {
        match error {
            None => {
                self.set(State::Running);
                self.apply_size();
                done(Ok(()));
            }
            Some(message) => self.fail(message, done),
        }
    }

    /// Resumes from `state`. The state goes before the guest runs: resumed
    /// twice, it would no longer match the disk. One that cannot be read
    /// boots afresh, as after a power cut, unless it only cannot be read yet.
    fn restore(self: &Rc<Self>, state: std::path::PathBuf, done: impl FnOnce(Outcome) + 'static) {
        let this = self.clone();
        let url = file_url(&state);
        let block = once(move |error| {
            if error.is_some() && session::is_locked() {
                return this.abandon(LOCKED.to_owned(), done);
            }
            if let Err(reason) = discard(&state) {
                return this.abandon(reason, done);
            }
            if let Some(message) = error {
                tracing::warn!(name = this.name(), message, "Cannot resume; booting");
                return this.boot(done);
            }
            this.resume(move |this, error| this.started(error, done));
        });
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe {
            self.vm
                .restoreMachineStateFromURL_completionHandler(&url, &block);
        }
    }

    fn resume(self: &Rc<Self>, done: impl FnOnce(&Rc<Self>, Option<String>) + 'static) {
        let this = self.clone();
        let block = once(move |error| done(&this, error));
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.vm.resumeWithCompletionHandler(&block) };
    }

    /// Gives up on a machine whose saved state cannot be removed. Its guest
    /// must not run while that state remains: the next start would resume it
    /// over a disk that moved on. Stopped here the two still match.
    fn abandon(self: &Rc<Self>, reason: String, done: impl FnOnce(Outcome) + 'static) {
        self.halt(move |this, refusal| {
            if let Some(message) = refusal {
                tracing::warn!(name = this.name(), message, "Cannot stop a machine");
            }
            this.fail(reason, done);
        });
    }

    /// Saves it and stops it. One that cannot be saved goes on running.
    pub(super) fn suspend(self: &Rc<Self>, done: impl FnOnce(Outcome) + 'static) {
        let Some(state) = self.spec.state_file.clone() else {
            return done(Err("This machine cannot be saved".to_owned()));
        };
        if self.state() != State::Running {
            return done(Err("The machine is not running".to_owned()));
        }
        self.set(State::Saving);
        let this = self.clone();
        let block = once(move |error| match error {
            Some(message) => {
                this.set(State::Running);
                done(Err(message));
            }
            None => this.save(state, done),
        });
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.vm.pauseWithCompletionHandler(&block) };
    }

    /// Writes the paused machine to `state`, then stops it.
    fn save(self: &Rc<Self>, state: std::path::PathBuf, done: impl FnOnce(Outcome) + 'static) {
        let this = self.clone();
        let url = file_url(&state);
        let block = once(move |error| {
            let Some(message) = error else {
                return this.halt(move |this, refusal| {
                    if let Some(message) = refusal {
                        tracing::warn!(name = this.name(), message, "Cannot stop a machine");
                    }
                    this.set(State::Stopped);
                    done(Ok(()));
                });
            };
            // Half a state must not be resumed.
            if let Err(reason) = discard(&state) {
                return this.abandon(reason, done);
            }
            this.resume(move |this, _| {
                this.set(State::Running);
                done(Err(message));
            });
        });
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe {
            self.vm
                .saveMachineStateToURL_completionHandler(&url, &block);
        }
    }

    /// Stops it at once. The framework refuses midway through a start or a
    /// save, which then goes on.
    pub(super) fn stop(self: &Rc<Self>, done: impl FnOnce(Outcome) + 'static) {
        if self.state() != State::Running {
            return done(Err("The machine is starting or being saved".to_owned()));
        }
        self.set(State::Saving);
        self.halt(move |this, refusal| match refusal {
            None => {
                this.set(State::Stopped);
                done(Ok(()));
            }
            Some(message) => {
                this.set(State::Running);
                done(Err(message));
            }
        });
    }

    fn halt(self: &Rc<Self>, done: impl FnOnce(&Rc<Self>, Option<String>) + 'static) {
        let this = self.clone();
        let block = once(move |error| done(&this, error));
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.vm.stopWithCompletionHandler(&block) };
    }

    pub(super) fn shut_down(&self) -> Outcome {
        // SAFETY: on the machine's queue.
        unsafe { self.vm.requestStopWithError() }.map_err(|error| description(&error))
    }

    /// Opens a stream to `port` in the guest.
    pub(super) fn connect(&self, port: u32, done: impl FnOnce(Result<OwnedFd, String>) + 'static) {
        // SAFETY: on the machine's queue.
        let device = unsafe { self.vm.socketDevices() }
            .firstObject()
            .and_then(|device| device.downcast::<VZVirtioSocketDevice>().ok());
        let Some(device) = device else {
            return done(Err("The machine has no socket device".to_owned()));
        };
        let done = Cell::new(Some(done));
        let block = RcBlock::new(
            move |connection: *mut VZVirtioSocketConnection, error: *mut NSError| {
                if let Some(done) = done.take() {
                    done(opened(connection, error));
                }
            },
        );
        // SAFETY: on the machine's queue; the framework copies the block and
        // calls it there.
        unsafe { device.connectToPort_completionHandler(port, &block) };
    }

    pub(super) fn open_screen(self: &Rc<Self>) {
        if self.screen.borrow().is_some() || !self.state().is_live() {
            return;
        }
        let size = CGSize::new(self.spec.width.into(), self.spec.height.into());
        let screen = Screen::open(&self.vm, self.name(), size);
        if screen.is_none() {
            tracing::error!(name = self.name(), "Cannot read the machine's screen");
        }
        self.screen.replace(screen);
    }

    pub(super) fn close_screen(&self) {
        // Dropped once the borrow ends: closing it calls into AppKit.
        let screen = self.screen.take();
        drop(screen);
    }

    pub(super) fn surface(&self) -> Option<Retained<AnyObject>> {
        self.screen.borrow().as_ref()?.surface()
    }

    pub(super) fn cursor(&self) -> Option<(Event, Option<Vec<u8>>)> {
        self.screen.borrow().as_ref()?.cursor(self.name())
    }

    pub(super) fn input(&self, input: &Input) {
        if let Some(screen) = &*self.screen.borrow() {
            input::post(screen, input);
        }
    }

    pub(super) fn resize(self: &Rc<Self>, width: u16, height: u16, retina: bool) {
        // Only macOS redraws itself for a new size.
        if !self.spec.fit || self.spec.guest() != Guest::Macos {
            return;
        }
        let (width, height) = protocol::screen_size(width.into(), height.into());
        let size = Size {
            width,
            height,
            retina,
        };
        if self.resizing.replace(Some(size)).is_none() {
            let this = self.clone();
            xpc::after(RESIZE_DELAY, move || this.apply_size());
        }
    }

    /// Gives a running guest the size last asked for. One on its way up gets
    /// it as it starts to run.
    fn apply_size(&self) {
        if self.state() != State::Running {
            return;
        }
        let Some(size) = self.resizing.take() else {
            return;
        };
        // SAFETY: on the machine's queue; a macOS guest's display takes
        // this configuration.
        let result = unsafe {
            let Some(display) = self
                .vm
                .graphicsDevices()
                .firstObject()
                .and_then(|device| device.displays().firstObject())
            else {
                return;
            };
            let ppi = if size.retina { DISPLAY_PPI } else { PLAIN_PPI };
            let configuration = VZMacGraphicsDisplayConfiguration::initWithWidthInPixels_heightInPixels_pixelsPerInch(
                VZMacGraphicsDisplayConfiguration::alloc(),
                isize::try_from(size.width).unwrap_or(isize::MAX),
                isize::try_from(size.height).unwrap_or(isize::MAX),
                ppi,
            );
            display.reconfigureWithConfiguration_error(&configuration)
        };
        if let Err(error) = result {
            tracing::warn!(
                name = self.name(),
                error = description(&error),
                "Cannot resize"
            );
        }
    }
}

fn discard(state: &Path) -> Outcome {
    match fs::remove_file(state) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(format!("{}: {error}", state.display()))
        }
        _ => Ok(()),
    }
}

/// A completion handler that calls `done` once, with what went wrong.
fn once(done: impl FnOnce(Option<String>) + 'static) -> RcBlock<dyn Fn(*mut NSError)> {
    let done = Cell::new(Some(done));
    RcBlock::new(move |error: *mut NSError| {
        // SAFETY: Virtualization passes null or an error that outlives this
        // call.
        let message = NonNull::new(error).map(|error| description(unsafe { error.as_ref() }));
        if let Some(done) = done.take() {
            done(message);
        }
    })
}

/// The connection's own descriptor, which outlives it: the connection is
/// closed here, and the copy is the caller's.
fn opened(
    connection: *mut VZVirtioSocketConnection,
    error: *mut NSError,
) -> Result<OwnedFd, String> {
    // SAFETY: Virtualization passes null or objects that outlive this call.
    let (connection, error) = unsafe { (connection.as_ref(), error.as_ref()) };
    let Some(connection) = connection else {
        return Err(error.map_or_else(String::new, description));
    };
    // SAFETY: the descriptor stays open until the connection closes below,
    // after it was copied.
    unsafe {
        let copied = BorrowedFd::borrow_raw(connection.fileDescriptor()).try_clone_to_owned();
        connection.close();
        copied
    }
    .map_err(|error| error.to_string())
}
