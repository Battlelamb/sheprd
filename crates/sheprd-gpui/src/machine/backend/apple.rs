//! Apple Virtualization.framework backend for macOS and Linux ARM64 guests:
//! live machines and their views. Configuration building is in
//! [`sheprd_machine_host::backend::apple`].
//!
//! `objc2-virtualization` marks every call `unsafe`, as it does not check
//! the framework's threading rules. Live VMs and views live on the main
//! thread (the machine's queue).
#![allow(unsafe_code)]

use super::StopReason;
use crate::machine::{Error, Name, Result, agent, configuration::Bundle, vm};
use block2::RcBlock;
use gpui::{App, AsyncApp, Task};
use objc2::{
    AnyThread as _, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::NSError;
use objc2_virtualization::{
    VZVirtioSocketConnection, VZVirtioSocketDevice, VZVirtualMachine, VZVirtualMachineDelegate,
    VZVirtualMachineView,
};
use sheprd_machine_host::backend::apple::{build_configuration, description, file_url};
use std::{
    cell::Cell,
    os::fd::{BorrowedFd, OwnedFd},
    path::Path,
    ptr::NonNull,
    rc::Rc,
    time::{Duration, Instant},
};

const VSOCK_POLL: Duration = Duration::from_millis(20);

/// Native GPUI-embeddable view displaying a live Apple VM.
pub(crate) type View = Retained<VZVirtualMachineView>;

define_class!(
    /// Hears a machine stop without being asked: the guest shut itself down,
    /// or the machine failed.
    // SAFETY: NSObject may be subclassed on the main thread, which
    // `MainThreadOnly` holds every use to, and `Watcher` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdMachineWatcher"]
    #[ivars = Name]
    struct Watcher;

    unsafe impl NSObjectProtocol for Watcher {}

    unsafe impl VZVirtualMachineDelegate for Watcher {
        #[unsafe(method(guestDidStopVirtualMachine:))]
        fn guest_did_stop(&self, _: &VZVirtualMachine) {
            vm::on_backend_stopped(self.ivars().clone(), StopReason::GuestStopped);
        }

        #[unsafe(method(virtualMachine:didStopWithError:))]
        fn did_stop(&self, _: &VZVirtualMachine, error: &NSError) {
            vm::on_backend_stopped(self.ivars().clone(), StopReason::Failed(description(error)));
        }
    }
);

impl Watcher {
    fn new(name: Name, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(name);
        // SAFETY: NSObject's initializer, on an instance with its ivars set.
        unsafe { msg_send![super(this), init] }
    }
}

/// One live Apple Virtualization.framework VM and its delegate.
#[derive(Clone)]
pub(crate) struct AppleVm {
    machine: Retained<VZVirtualMachine>,
    _watcher: Retained<Watcher>,
}

impl AppleVm {
    /// Builds and wires a stopped `VZVirtualMachine` from `bundle` on the main thread.
    pub(crate) fn create(name: Name, bundle: &Bundle) -> Result<Self> {
        let mtm = MainThreadMarker::new().ok_or(Error::Unsupported)?;
        // SAFETY: a class property.
        if !unsafe { VZVirtualMachine::isSupported() } {
            return Err(Error::Unsupported);
        }
        let configuration = build_configuration(bundle)?;
        // SAFETY: on the main thread, so the machine's queue is the main queue,
        // which Apple's view requires. The configuration was validated.
        let machine = unsafe {
            VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &configuration)
        };
        let watcher = Watcher::new(name, mtm);
        // SAFETY: `AppleVm` keeps the delegate alive, which the machine holds weakly.
        unsafe { machine.setDelegate(Some(ProtocolObject::from_ref(&*watcher))) };
        Ok(Self {
            machine,
            _watcher: watcher,
        })
    }

    pub(crate) fn start(
        &self,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        let block = once(app, done);
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.machine.startWithCompletionHandler(&block) };
    }

    pub(crate) fn restore(
        &self,
        state: &Path,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        let url = file_url(state);
        let block = once(app, done);
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe {
            self.machine
                .restoreMachineStateFromURL_completionHandler(&url, &block)
        };
    }

    pub(crate) fn resume(
        &self,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        let block = once(app, done);
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.machine.resumeWithCompletionHandler(&block) };
    }

    pub(crate) fn pause(
        &self,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        let block = once(app, done);
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.machine.pauseWithCompletionHandler(&block) };
    }

    pub(crate) fn save_state(
        &self,
        state: &Path,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        let url = file_url(state);
        let block = once(app, done);
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe {
            self.machine
                .saveMachineStateToURL_completionHandler(&url, &block)
        };
    }

    pub(crate) fn stop(
        &self,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        let block = once(app, done);
        // SAFETY: on the machine's queue; the framework copies the block.
        unsafe { self.machine.stopWithCompletionHandler(&block) };
    }

    pub(crate) fn request_stop(&self) -> Result<()> {
        // SAFETY: on the machine's queue.
        unsafe { self.machine.requestStopWithError() }
            .map_err(|error| Error::Framework(description(&error)))
    }

    /// Opens a host-to-guest vsock stream on `port`.
    pub(crate) fn connect_vsock(
        &self,
        name: &Name,
        port: u32,
        cx: &mut App,
    ) -> Task<agent::Result<OwnedFd>> {
        // SAFETY: on the main thread, the machine's queue.
        let device = unsafe { self.machine.socketDevices() }
            .firstObject()
            .and_then(|device| device.downcast::<VZVirtioSocketDevice>().ok());
        let Some(device) = device else {
            return Task::ready(Err(agent::Error::NotRunning(name.clone())));
        };
        let answer: Rc<Cell<Option<agent::Result<OwnedFd>>>> = Rc::default();
        let block = {
            let answer = answer.clone();
            let name = name.clone();
            RcBlock::new(
                move |connection: *mut VZVirtioSocketConnection, error: *mut NSError| {
                    answer.set(Some(opened_vsock(&name, connection, error)));
                },
            )
        };
        // SAFETY: on the machine's queue; the framework copies the block and calls it there.
        unsafe { device.connectToPort_completionHandler(port, &block) };
        let name = name.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let start = Instant::now();
            loop {
                if let Some(answer) = answer.take() {
                    return answer;
                }
                if start.elapsed() > agent::CONNECT {
                    return Err(agent::Error::Unreachable {
                        name,
                        reason: "no answer".to_owned(), // i18n: data
                    });
                }
                cx.background_executor().timer(VSOCK_POLL).await;
            }
        })
    }
}

/// Creates a new unattached `VZVirtualMachineView` on the main thread.
pub(crate) fn create_view() -> Result<View> {
    let mtm = MainThreadMarker::new().ok_or(Error::Unsupported)?;
    // SAFETY: an unattached view, made and set up on the main thread. The
    // host's own Cmd-Tab and Spotlight stay the host's.
    Ok(unsafe {
        let view = VZVirtualMachineView::new(mtm);
        view.setCapturesSystemKeys(false);
        view
    })
}

/// Attaches `view` to `vm`, enabling dynamic display resize only when requested
/// and supported by the guest configuration.
pub(crate) fn attach_view(view: &VZVirtualMachineView, vm: &AppleVm, auto_resize: bool) {
    // SAFETY: the view and the machine are both on the main thread.
    unsafe {
        view.setAutomaticallyReconfiguresDisplay(auto_resize);
        view.setVirtualMachine(Some(&vm.machine));
    }
}

/// Detaches `view` from its virtual machine.
pub(crate) fn detach_view(view: &VZVirtualMachineView) {
    // SAFETY: on the main thread, where the view lives.
    unsafe { view.setVirtualMachine(None) };
}

/// A completion handler that calls `done` once, with what went wrong.
fn once(
    app: AsyncApp,
    done: impl FnOnce(Option<String>, &mut App) + 'static,
) -> RcBlock<dyn Fn(*mut NSError)> {
    let done = Cell::new(Some(done));
    RcBlock::new(move |error: *mut NSError| {
        // SAFETY: Virtualization passes null or an error that outlives this call.
        let message = NonNull::new(error).map(|error| description(unsafe { error.as_ref() }));
        if let Some(done) = done.take() {
            app.update(|cx| done(message, cx));
        }
    })
}

/// The connection's own descriptor, which outlives it: the connection is
/// closed here, and the copy is the caller's.
fn opened_vsock(
    name: &Name,
    connection: *mut VZVirtioSocketConnection,
    error: *mut NSError,
) -> agent::Result<OwnedFd> {
    // SAFETY: Virtualization passes null or objects that outlive this call.
    let (connection, error) = unsafe { (connection.as_ref(), error.as_ref()) };
    let unreachable = |reason: String| agent::Error::Unreachable {
        name: name.clone(),
        reason,
    };
    let Some(connection) = connection else {
        return Err(unreachable(error.map_or_else(String::new, description)));
    };
    // SAFETY: the descriptor stays open until the connection closes below,
    // after it was copied.
    let copied = unsafe {
        let fd = BorrowedFd::borrow_raw(connection.fileDescriptor());
        let copied = fd.try_clone_to_owned();
        connection.close();
        copied
    };
    copied.map_err(agent::Error::Io)
}
