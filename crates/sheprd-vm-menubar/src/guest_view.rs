//! A machine's live screen, which the window embeds. Frames come straight
//! from the service that runs the machine, and the person's mouse and
//! keyboard go back to it, so a Mac fresh from Apple can be set up here
//! before Sheprd Agent is in it.
//!
//! Input reaches the guest only while this app holds the person's lease on
//! the machine, which the broker is asked about first, so looking on never
//! disturbs whoever drives it.

use crate::viewer::{
    HumanLeases,
    gate::{Answer, Gate, checker},
    status_line,
};
use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::{MainThreadMarker, rc::Retained};
use sheprd_machine_broker::vm_service;
use sheprd_machine_broker_client::protocol::LeaseId;
use sheprd_vm::{
    client::{Client, News},
    protocol::{Event, Input, Pointer, Request},
    view::{Host, MachineView},
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    path::PathBuf,
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::{Arc, mpsc::Sender},
    time::{Duration, Instant},
};

/// How often it asks for the screen until the first frame comes.
const RETRY: Duration = Duration::from_secs(1);

/// A machine's screen and its connection to the service.
struct Link {
    machine: String,
    leases: HumanLeases,
    client: RefCell<Option<Client>>,
    asked: Cell<Option<Instant>>,
    opened: Instant,
    /// When the person tried to use a machine they do not drive.
    hint: Cell<Option<Instant>>,
    /// Input on its way, and who asks the broker whether it may pass.
    gate: RefCell<Gate<Request>>,
    asks: RefCell<Option<Sender<LeaseId>>>,
    /// Input was held back, so the guest may not know it has the keyboard.
    withheld: Cell<bool>,
}

impl Link {
    fn driving(&self) -> bool {
        self.leases.get(&self.machine).is_some()
    }

    fn send(&self, request: &Request) {
        if let Some(client) = self.client.borrow().as_ref() {
            client.send(request);
        }
    }

    /// Sends input once the broker says that the person still drives.
    fn input(&self, request: &Request, input: &Input) {
        let lease = if lets_go(input) {
            None
        } else {
            let Some(lease) = self.leases.get(&self.machine) else {
                return;
            };
            Some(lease)
        };
        let passed = self.gate.borrow_mut().push(lease, request.clone());
        if let Some(request) = passed {
            self.send(&request);
        }
        self.ask();
    }

    fn ask(&self) {
        let Some(lease) = self.gate.borrow_mut().ask() else {
            return;
        };
        let asked = self
            .asks
            .borrow()
            .as_ref()
            .is_some_and(|asks| asks.send(lease.clone()).is_ok());
        if !asked {
            self.answered(&lease, Answer::Unknown);
        }
    }

    fn answered(&self, lease: &LeaseId, answer: Answer) {
        match answer {
            Answer::Holds { .. } => {}
            Answer::Lost => self.leases.forget(&self.machine, lease),
            Answer::Unknown => self.withheld.set(true),
        }
        let passed = self.gate.borrow_mut().answer(&answer);
        for request in &passed {
            self.send(request);
        }
        self.ask();
    }
}

/// Whether `input` only ends what the guest holds.
fn lets_go(input: &Input) -> bool {
    /// Shift, Control, Option, Command, the keypad, Help and Fn.
    const HELD: usize = 0x00fe_0000;
    /// Its press may leave no flag, and it holds nothing down.
    const CAPS_LOCK: u16 = 57;
    match input {
        Input::Key { down, .. } => !down,
        Input::Modifiers { code, modifiers } => *code != CAPS_LOCK && modifiers & HELD == 0,
        Input::Pointer { pointer, .. } => matches!(pointer, Pointer::Up(_)),
        Input::Gesture { .. } => false,
        Input::Focus { focused } => !focused,
    }
}

struct Screen(Rc<Link>);

impl Host for Screen {
    fn send(&self, request: &Request) {
        match request {
            Request::Input { input, .. } => self.0.input(request, input),
            _ => self.0.send(request),
        }
    }

    fn touched(&self) {
        if !self.0.driving() {
            self.0.hint.set(Some(Instant::now()));
        }
    }

    fn may_drive(&self) -> bool {
        self.0.driving()
    }

    fn takes_shortcuts(&self) -> bool {
        true
    }
}

/// A machine's live screen as an `NSView`, to embed in a window. Dropping it
/// stops the frames.
pub struct GuestView {
    link: Rc<Link>,
    view: Retained<MachineView>,
}

impl GuestView {
    /// Starts showing `machine`. Input reaches it only while `leases` holds
    /// the person's lease on it, and the broker at `broker` honours it. `None`
    /// off the main thread.
    pub fn open(machine: &str, leases: HumanLeases, broker: PathBuf) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let link = Rc::new(Link {
            machine: machine.to_owned(),
            leases,
            client: RefCell::default(),
            asked: Cell::default(),
            opened: Instant::now(),
            hint: Cell::default(),
            gate: RefCell::default(),
            asks: RefCell::default(),
            withheld: Cell::default(),
        });
        let asker = Arc::new(MainThreadBound::new(Rc::downgrade(&link), mtm));
        let asks = checker(broker, machine.to_owned(), move |lease, answer| {
            let asker = Arc::clone(&asker);
            DispatchQueue::main().exec_async(move || {
                let link = MainThreadMarker::new().and_then(|mtm| asker.get(mtm).upgrade());
                if let Some(link) = link {
                    link.answered(&lease, answer);
                }
            });
        });
        link.asks.replace(asks);
        let view = MachineView::new(machine.to_owned(), Box::new(Screen(Rc::clone(&link))))?;
        let this = Self { link, view };
        this.keep_up();
        Some(this)
    }

    /// Asks for the screen until it shows, and lets go of the guest's
    /// keyboard once the person stops driving. Call it a few times a second.
    pub fn keep_up(&self) {
        if self.link.withheld.take() {
            self.view.let_go();
        }
        self.view.settle_focus();
        let link = &self.link;
        let waited = link.asked.get().is_none_or(|asked| asked.elapsed() > RETRY);
        if self.view.screen().is_some() || !waited {
            return;
        }
        link.asked.set(Some(Instant::now()));
        if link.client.borrow().is_none() {
            let client = connect(&link.machine, Rc::downgrade(link), &self.view);
            link.client.replace(client);
        }
        // Greeted, it also says when the machine ends.
        link.send(&Request::Hello);
        self.view.attach(false);
    }

    pub fn machine(&self) -> &str {
        &self.link.machine
    }

    /// The `NSView`, alive for as long as this value.
    pub fn as_ptr(&self) -> NonNull<c_void> {
        NonNull::from(&*self.view).cast()
    }

    /// The guest's screen in pixels, once known.
    pub fn guest_size(&self) -> Option<(u32, u32)> {
        self.view.screen()
    }

    /// What to say over the picture, if anything.
    pub fn status(&self) -> Option<&'static str> {
        let link = &self.link;
        let waited = self.view.screen().is_none().then(|| link.opened.elapsed());
        let hinted = link.hint.get().map(|hint| hint.elapsed());
        status_line(link.driving(), waited, hinted)
    }
}

impl Drop for GuestView {
    fn drop(&mut self) {
        self.view.let_go();
        let last = self.link.gate.borrow_mut().close();
        for request in &last {
            self.link.send(request);
        }
        // The view and the connection know of each other through the link.
        if let Some(client) = self.link.client.take() {
            client.send(&Request::Unwatch {
                name: self.link.machine.clone(),
            });
            client.close();
        }
        self.view.detach();
    }
}

/// Connects to the service that runs `machine` and shows its frames in
/// `view`. One that was never set up runs nothing, and is left alone.
fn connect(machine: &str, link: Weak<Link>, view: &Retained<MachineView>) -> Option<Client> {
    let service = match vm_service() {
        Ok(service) => service,
        Err(error) => {
            tracing::warn!(%error, "Cannot find the machine service");
            return None;
        }
    };
    if !service.is_installed() {
        return None;
    }
    let machine = machine.to_owned();
    let view = view.clone();
    let opened = Client::open(service.label(), move |news| match news {
        News::Event {
            event: Event::Frame { name },
            surface: Some(surface),
            ..
        } if name == machine && link.strong_count() > 0 => view.show(&surface),
        News::Event {
            event: event @ Event::Cursor { .. },
            picture,
            ..
        } => view.take_cursor(&event, picture.as_deref()),
        News::Event {
            event: Event::Changed { machine: changed },
            ..
        } if changed.name == machine && !changed.state.is_live() => view.detach(),
        News::Event { .. } => {}
        News::Lost { closed } => {
            view.detach();
            if closed && let Some(link) = link.upgrade() {
                link.client.take();
            }
        }
    });
    opened
        .inspect_err(|error| tracing::warn!(%error, "Cannot reach the machine service"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_letting_go_needs_no_lease() {
        let modifiers = |code, modifiers| Input::Modifiers { code, modifiers };
        let focus = |focused| Input::Focus { focused };
        let pointer = |pointer| Input::Pointer {
            pointer,
            x: 0.,
            y: 0.,
            modifiers: 0,
            clicks: 1,
        };
        let left = sheprd_vm::protocol::Button::Left;
        // Shift let go, Shift held, and Caps Lock on and off.
        assert!(lets_go(&modifiers(56, 0x100)));
        assert!(!lets_go(&modifiers(56, 0x0002_0102)));
        assert!(!lets_go(&modifiers(57, 0x0001_0100)) && !lets_go(&modifiers(57, 0x100)));
        assert!(lets_go(&focus(false)) && !lets_go(&focus(true)));
        assert!(lets_go(&pointer(Pointer::Up(left))));
        assert!(!lets_go(&pointer(Pointer::Down(left))) && !lets_go(&pointer(Pointer::Moved)));
    }
}
