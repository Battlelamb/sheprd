//! A machine's live screen, which the window embeds. Frames come straight
//! from the service that runs the machine, and the person's mouse and
//! keyboard go back to it, so a Mac fresh from Apple can be set up here
//! before Sheprd Agent is in it.
//!
//! Input reaches the guest only while this app holds the person's lease on
//! the machine, so looking on never disturbs the agent that drives it.

use crate::viewer::{HumanLeases, status_line};
use objc2::rc::Retained;
use sheprd_machine_broker::vm_service;
use sheprd_vm::{
    client::{Client, News},
    protocol::{Event, Request},
    view::{Host, MachineView},
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    rc::{Rc, Weak},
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
}

struct Screen(Rc<Link>);

impl Host for Screen {
    fn send(&self, request: &Request) {
        self.0.send(request);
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
    /// the person's lease on it. `None` off the main thread.
    pub fn open(machine: &str, leases: HumanLeases) -> Option<Self> {
        let link = Rc::new(Link {
            machine: machine.to_owned(),
            leases,
            client: RefCell::default(),
            asked: Cell::default(),
            opened: Instant::now(),
            hint: Cell::default(),
        });
        let view = MachineView::new(machine.to_owned(), Box::new(Screen(Rc::clone(&link))))?;
        let this = Self { link, view };
        this.keep_up();
        Some(this)
    }

    /// Asks for the screen until it shows, and lets go of the guest's
    /// keyboard once the person stops driving. Call it a few times a second.
    pub fn keep_up(&self) {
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
