//! The little of XPC the service and its client need, with the pointers kept
//! in here. Every handler runs on the main queue, where the machines, the
//! views, and the app live, so nothing here is `Send`.
#![allow(unsafe_code)]

use crate::{Error, Result, peer};
use block2::{Block, RcBlock};
use dispatch2::DispatchQueue;
use objc2::{Message as _, rc::Retained, runtime::AnyObject};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    cell::Cell,
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::fd::{AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd},
    ptr::NonNull,
    time::Duration,
};

type Raw = *mut c_void;

/// The message itself, as JSON.
const BODY: &CStr = c"body";
const SOCKET: &CStr = c"socket";
const SURFACE: &CStr = c"surface";
const PICTURE: &CStr = c"picture";
/// Far above any message either side sends.
const MAX_BODY: usize = 1024 * 1024;
const MAX_PICTURE: usize = 4 * 1024 * 1024;
/// `XPC_CONNECTION_MACH_SERVICE_LISTENER`.
const LISTENER: u64 = 1;

#[repr(C)]
struct Opaque {
    _private: [u8; 0],
}

unsafe extern "C" {
    static _xpc_type_connection: Opaque;
    static _xpc_type_dictionary: Opaque;
    static _xpc_error_connection_interrupted: Opaque;

    fn xpc_retain(object: Raw) -> Raw;
    fn xpc_release(object: Raw);
    fn xpc_get_type(object: Raw) -> *const Opaque;
    fn xpc_dictionary_create(keys: *const *const c_char, values: *const Raw, count: usize) -> Raw;
    fn xpc_dictionary_create_reply(original: Raw) -> Raw;
    fn xpc_dictionary_get_remote_connection(dictionary: Raw) -> Raw;
    fn xpc_dictionary_set_data(d: Raw, key: *const c_char, bytes: *const c_void, length: usize);
    fn xpc_dictionary_get_data(d: Raw, key: *const c_char, length: *mut usize) -> *const c_void;
    fn xpc_dictionary_set_fd(dictionary: Raw, key: *const c_char, fd: c_int);
    fn xpc_dictionary_dup_fd(dictionary: Raw, key: *const c_char) -> c_int;
    fn xpc_dictionary_set_value(dictionary: Raw, key: *const c_char, value: Raw);
    fn xpc_dictionary_get_value(dictionary: Raw, key: *const c_char) -> Raw;
    fn xpc_connection_create_mach_service(
        name: *const c_char,
        queue: *const DispatchQueue,
        flags: u64,
    ) -> Raw;
    fn xpc_connection_set_target_queue(connection: Raw, queue: *const DispatchQueue);
    fn xpc_connection_set_event_handler(connection: Raw, handler: &Block<dyn Fn(Raw)>);
    fn xpc_connection_resume(connection: Raw);
    fn xpc_connection_cancel(connection: Raw);
    fn xpc_connection_send_message(connection: Raw, message: Raw);
    fn xpc_connection_send_message_with_reply(
        connection: Raw,
        message: Raw,
        queue: *const DispatchQueue,
        handler: &Block<dyn Fn(Raw)>,
    );
    fn dispatch_time(when: u64, delta: i64) -> u64;
    fn dispatch_after(when: u64, queue: *const DispatchQueue, block: &Block<dyn Fn()>);
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceCreateXPCObject(surface: *const c_void) -> Raw;
    fn IOSurfaceLookupFromXPCObject(object: Raw) -> *mut c_void;
    fn IOSurfaceGetTypeID() -> usize;
}

unsafe extern "C" {
    fn CFGetTypeID(object: *const c_void) -> usize;
}

fn main_queue() -> *const DispatchQueue {
    DispatchQueue::main()
}

/// Runs `work` on the main queue once `delay` has passed.
pub fn after(delay: Duration, work: impl FnOnce() + 'static) {
    let work = Cell::new(Some(work));
    let block = RcBlock::new(move || {
        if let Some(work) = work.take() {
            work();
        }
    });
    let delta = i64::try_from(delay.as_nanos()).unwrap_or(i64::MAX);
    // SAFETY: the queue is the main one, which always exists, and dispatch
    // copies the block.
    unsafe { dispatch_after(dispatch_time(0, delta), main_queue(), &block) };
}

/// A retained XPC object.
struct Object(NonNull<c_void>);

impl Object {
    /// Takes over a reference the caller owns.
    ///
    /// # Safety
    ///
    /// `raw` is null or an XPC object with a reference to give away.
    unsafe fn owned(raw: Raw) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }

    /// # Safety
    ///
    /// `raw` is null or a live XPC object.
    unsafe fn retained(raw: Raw) -> Option<Self> {
        let raw = NonNull::new(raw)?;
        // SAFETY: as the caller promises.
        unsafe { xpc_retain(raw.as_ptr()) };
        Some(Self(raw))
    }

    fn raw(&self) -> Raw {
        self.0.as_ptr()
    }

    fn is(&self, kind: &'static Opaque) -> bool {
        // SAFETY: a live object, as `self` holds it.
        std::ptr::eq(unsafe { xpc_get_type(self.raw()) }, kind)
    }
}

impl Clone for Object {
    fn clone(&self) -> Self {
        // SAFETY: a live object, as `self` holds it.
        unsafe { xpc_retain(self.raw()) };
        Self(self.0)
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: gives back the reference `self` holds.
        unsafe { xpc_release(self.raw()) };
    }
}

/// Whether `object` is an `IOSurface`.
pub fn is_surface(object: &AnyObject) -> bool {
    let object: *const AnyObject = object;
    // SAFETY: every Objective-C object answers Core Foundation's type query.
    unsafe { CFGetTypeID(object.cast()) == IOSurfaceGetTypeID() }
}

/// One message, with what travels beside its JSON.
pub struct Message(Object);

impl Message {
    pub fn new(body: &impl Serialize) -> Result<Self> {
        // SAFETY: an empty dictionary needs no keys or values.
        let raw = unsafe { xpc_dictionary_create(std::ptr::null(), std::ptr::null(), 0) };
        // SAFETY: a new object, owned here.
        Self(unsafe { Object::owned(raw) }.ok_or(Error::Lost)?).with_body(body)
    }

    /// An answer to `self`, or `None` if it asked for none.
    pub fn reply(&self, body: &impl Serialize) -> Option<Self> {
        // SAFETY: `self` is a received dictionary.
        let reply = unsafe { Object::owned(xpc_dictionary_create_reply(self.0.raw())) }?;
        Self(reply).with_body(body).ok()
    }

    /// Sends an answer made with [`Self::reply`] to whoever asked.
    pub fn send_reply(self) {
        // SAFETY: a reply knows the connection its question came over.
        unsafe {
            let connection = xpc_dictionary_get_remote_connection(self.0.raw());
            if !connection.is_null() {
                xpc_connection_send_message(connection, self.0.raw());
            }
        }
    }

    fn with_body(self, body: &impl Serialize) -> Result<Self> {
        let body = serde_json::to_vec(body)?;
        self.set_data(BODY, &body);
        Ok(self)
    }

    pub fn body<T: DeserializeOwned>(&self) -> Result<T> {
        let body = self.data(BODY, MAX_BODY).ok_or(Error::Lost)?;
        Ok(serde_json::from_slice(body)?)
    }

    fn set_data(&self, key: &CStr, data: &[u8]) {
        // SAFETY: XPC copies the key and the bytes.
        unsafe {
            xpc_dictionary_set_data(self.0.raw(), key.as_ptr(), data.as_ptr().cast(), data.len());
        }
    }

    fn data(&self, key: &CStr, limit: usize) -> Option<&[u8]> {
        let mut length = 0;
        // SAFETY: the bytes belong to the dictionary, which `self` keeps and
        // nothing changes once it was sent or received.
        unsafe {
            let bytes = xpc_dictionary_get_data(self.0.raw(), key.as_ptr(), &mut length);
            (!bytes.is_null() && length <= limit)
                .then(|| std::slice::from_raw_parts(bytes.cast(), length))
        }
    }

    pub fn with_picture(self, picture: &[u8]) -> Self {
        self.set_data(PICTURE, picture);
        self
    }

    pub fn picture(&self) -> Option<&[u8]> {
        self.data(PICTURE, MAX_PICTURE)
    }

    pub fn with_socket(self, socket: BorrowedFd<'_>) -> Self {
        // SAFETY: an open descriptor, which XPC copies.
        unsafe { xpc_dictionary_set_fd(self.0.raw(), SOCKET.as_ptr(), socket.as_raw_fd()) };
        self
    }

    pub fn socket(&self) -> Option<OwnedFd> {
        // SAFETY: a new descriptor, or -1 where there is none.
        unsafe {
            let fd = xpc_dictionary_dup_fd(self.0.raw(), SOCKET.as_ptr());
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
        }
    }

    /// Adds `surface`, unless it is not an `IOSurface`.
    pub fn with_surface(self, surface: &AnyObject) -> Self {
        if is_surface(surface) {
            let surface: *const AnyObject = surface;
            // SAFETY: an `IOSurface`, as was just checked. The dictionary
            // retains the object made here, which `Object` then gives back.
            unsafe {
                if let Some(object) = Object::owned(IOSurfaceCreateXPCObject(surface.cast())) {
                    xpc_dictionary_set_value(self.0.raw(), SURFACE.as_ptr(), object.raw());
                }
            }
        }
        self
    }

    pub fn surface(&self) -> Option<Retained<AnyObject>> {
        // SAFETY: the lookup checks what it is given, and hands back a
        // reference this takes over. An `IOSurface` is an Objective-C object.
        unsafe {
            let object = xpc_dictionary_get_value(self.0.raw(), SURFACE.as_ptr());
            if object.is_null() {
                return None;
            }
            Retained::from_raw(IOSurfaceLookupFromXPCObject(object).cast())
        }
    }
}

/// What arrives on a connection.
pub enum Incoming {
    Message(Message),
    /// The other side is gone. On a client's connection the next message
    /// starts the service again, unless the connection is `closed`.
    Lost {
        closed: bool,
    },
}

fn incoming(raw: Raw) -> Option<Incoming> {
    // SAFETY: XPC hands a handler a live object.
    let object = unsafe { Object::retained(raw) }?;
    // SAFETY: reads the addresses of two constants.
    let (dictionary, interrupted) = unsafe {
        (
            &_xpc_type_dictionary,
            &raw const _xpc_error_connection_interrupted,
        )
    };
    if object.is(dictionary) {
        return Some(Incoming::Message(Message(object)));
    }
    Some(Incoming::Lost {
        closed: !std::ptr::eq(object.raw().cast_const().cast(), interrupted),
    })
}

#[derive(Clone)]
pub struct Connection(Object);

impl Connection {
    /// Connects to the service launchd knows as `service`, which the first
    /// message starts.
    pub fn open(service: &str, handler: impl Fn(Incoming) + 'static) -> Result<Self> {
        let this = Self(mach_service(service, 0)?);
        this.listen(handler);
        Ok(this)
    }

    fn listen(&self, handler: impl Fn(Incoming) + 'static) {
        let block = RcBlock::new(move |raw: Raw| {
            if let Some(incoming) = incoming(raw) {
                handler(incoming);
            }
        });
        // SAFETY: a connection that was not resumed yet. XPC copies the block
        // and calls it on the main queue.
        unsafe {
            xpc_connection_set_target_queue(self.0.raw(), main_queue());
            xpc_connection_set_event_handler(self.0.raw(), &block);
            xpc_connection_resume(self.0.raw());
        }
    }

    pub fn send(&self, message: &Message) {
        // SAFETY: both are live.
        unsafe { xpc_connection_send_message(self.0.raw(), message.0.raw()) };
    }

    /// Sends `message`, and hands its answer to `done` on the main queue.
    pub fn request(&self, message: &Message, done: impl FnOnce(Result<Message>) + 'static) {
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |raw: Raw| {
            let Some(done) = done.take() else {
                return;
            };
            done(match incoming(raw) {
                Some(Incoming::Message(message)) => Ok(message),
                Some(Incoming::Lost { .. }) | None => Err(Error::Lost),
            });
        });
        // SAFETY: both are live; XPC copies the block and calls it once, on
        // the main queue.
        unsafe {
            xpc_connection_send_message_with_reply(
                self.0.raw(),
                message.0.raw(),
                main_queue(),
                &block,
            );
        }
    }

    /// Ends the connection; its handler hears it as lost.
    pub fn close(&self) {
        // SAFETY: a live connection.
        unsafe { xpc_connection_cancel(self.0.raw()) };
    }
}

fn mach_service(service: &str, flags: u64) -> Result<Object> {
    let name = CString::new(service).map_err(|_| Error::Lost)?;
    // SAFETY: a valid name; XPC hands back a connection owned here.
    unsafe {
        Object::owned(xpc_connection_create_mach_service(
            name.as_ptr(),
            main_queue(),
            flags,
        ))
    }
    .ok_or(Error::Lost)
}

/// The service's end of `service`: `accept` gets each client as it connects
/// and returns the handler of its messages. `refused` runs if launchd does
/// not know this process as the service. Programs of other teams are not
/// heard.
pub struct Listener {
    _connection: Object,
}

impl Listener {
    pub fn new<H: Fn(Incoming) + 'static>(
        service: &str,
        accept: impl Fn(Connection) -> H + 'static,
        refused: impl Fn() + 'static,
    ) -> Result<Self> {
        let listener = mach_service(service, LISTENER)?;
        match peer::own_team()? {
            // SAFETY: a live listener that was not resumed yet.
            Some(team) => unsafe { peer::require(listener.raw(), &team)? },
            None => tracing::warn!("A local build: any program of this user may connect"),
        }
        let block = RcBlock::new(move |raw: Raw| {
            // SAFETY: XPC hands a handler a live object.
            let Some(peer) = (unsafe { Object::retained(raw) }) else {
                return;
            };
            // SAFETY: reads the address of a constant.
            if !peer.is(unsafe { &_xpc_type_connection }) {
                return refused();
            }
            let connection = Connection(peer);
            let handler = accept(connection.clone());
            connection.listen(handler);
        });
        // SAFETY: a listener that was not resumed yet; XPC copies the block.
        unsafe {
            xpc_connection_set_event_handler(listener.raw(), &block);
            xpc_connection_resume(listener.raw());
        }
        Ok(Self {
            _connection: listener,
        })
    }
}

/// Keeps `object` alive apart from where it was borrowed.
pub fn keep(object: &AnyObject) -> Retained<AnyObject> {
    object.retain()
}
