//! The AppKit view of a machine's screen, which the window embeds: draws a
//! [`ViewerSession`]'s frames and turns the person's mouse and keyboard into
//! guest-agent requests.
//!
//! All broker I/O stays on the session's threads; this view only reads the
//! session's latest state on a timer and queues input.

#![allow(unsafe_code)]

use crate::viewer::{
    HumanLeases, ViewerSession,
    input::{
        ClickSequencer, ScrollAccumulator, direct_key, fit_rect, named_key, pointer_release,
        to_guest, to_guest_clamped, typed_text,
    },
    status_line,
};
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSColor, NSEvent, NSImage, NSRectFill, NSResponder, NSTextInputClient, NSView,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedString, NSAttributedStringKey, NSData, NSNotFound,
    NSObject, NSObjectProtocol, NSPoint, NSRange, NSRangePointer, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer, NSUInteger,
};
use sheprd_machine_broker_client::agent::{MachineButton, Request as AgentRequest};
use std::{
    cell::RefCell,
    ffi::c_void,
    path::PathBuf,
    ptr::NonNull,
    time::{Duration, Instant},
};

/// How often the view picks up a new frame.
const REFRESH_SECONDS: f64 = 1.0 / 30.0;

struct Press {
    view: (f64, f64),
    guest: (u32, u32),
    button: MachineButton,
}

#[derive(Default)]
struct ViewState {
    session: Option<ViewerSession>,
    timer: Option<Retained<NSTimer>>,
    image: Option<Retained<NSImage>>,
    generation: u64,
    guest: Option<(u32, u32)>,
    press: Option<Press>,
    clicks: ClickSequencer,
    scroll: ScrollAccumulator,
    /// Text an input method or dead key is still composing.
    marked: String,
    /// The key being interpreted, for `doCommandBySelector:`.
    command_key: Option<AgentRequest>,
}

define_class!(
    // SAFETY: NSView may be subclassed on the main thread, which
    // `MainThreadOnly` holds every use to; `ViewState` has no self references.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdVmViewerView"]
    #[ivars = RefCell<ViewState>]
    struct ViewerView;

    unsafe impl NSObjectProtocol for ViewerView {}

    impl ViewerView {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            NSColor::blackColor().setFill();
            NSRectFill(bounds);
            let state = self.ivars().borrow();
            if let (Some(image), Some(guest)) = (state.image.as_ref(), state.guest)
                && let Some(rect) = fit_rect(bounds.size.width, bounds.size.height, guest)
            {
                image.drawInRect(NSRect::new(
                    NSPoint::new(rect.x, rect.y),
                    NSSize::new(rect.width, rect.height),
                ));
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.press(event, MachineButton::Left);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.press(event, MachineButton::Right);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.release(event);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.release(event);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            if let Some((_, guest)) = self.locate(event) {
                self.send(AgentRequest::Move {
                    x: guest.0,
                    y: guest.1,
                });
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            // Looking on, a scroll moves the page the screen is part of.
            if !self.controlling() {
                unsafe {
                    let _: () = msg_send![super(self), scrollWheel: event];
                }
                return;
            }
            let Some((_, guest)) = self.locate(event) else {
                return;
            };
            let notches = self.ivars().borrow_mut().scroll.push(
                event.scrollingDeltaX(),
                event.scrollingDeltaY(),
                event.hasPreciseScrollingDeltas(),
            );
            if let Some((delta_x, delta_y)) = notches {
                self.send(AgentRequest::Scroll {
                    x: guest.0,
                    y: guest.1,
                    delta_x,
                    delta_y,
                });
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.forward_key(event);
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            self.key_equivalent(event)
        }

        #[unsafe(method(onTick:))]
        fn on_tick(&self, _timer: &NSTimer) {
            let due = self.ivars().borrow_mut().clicks.tick(Instant::now());
            if let Some(click) = due {
                self.send(click);
            }
            self.refresh();
        }
    }

    // Lets AppKit compose text (dead keys, input methods) before it goes to
    // the guest as typed characters. The view keeps no text of its own.
    unsafe impl NSTextInputClient for ViewerView {
        #[unsafe(method(insertText:replacementRange:))]
        unsafe fn insert_text(&self, string: &AnyObject, _replacement: NSRange) {
            self.ivars().borrow_mut().marked.clear();
            if let Some(request) = typed_text(&text_of(string)) {
                self.send(request);
            }
        }

        #[unsafe(method(doCommandBySelector:))]
        unsafe fn do_command(&self, _selector: Sel) {
            let key = self.ivars().borrow_mut().command_key.take();
            if let Some(request) = key {
                self.send(request);
            }
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        unsafe fn set_marked_text(&self, string: &AnyObject, _selected: NSRange, _replacement: NSRange) {
            self.ivars().borrow_mut().marked = text_of(string);
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            self.ivars().borrow_mut().marked.clear();
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            NSRange::new(NSNotFound as NSUInteger, 0)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            let length = self.ivars().borrow().marked.encode_utf16().count();
            if length == 0 {
                NSRange::new(NSNotFound as NSUInteger, 0)
            } else {
                NSRange::new(0, length)
            }
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            !self.ivars().borrow().marked.is_empty()
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        unsafe fn attributed_substring(
            &self,
            _range: NSRange,
            _actual: NSRangePointer,
        ) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        unsafe fn first_rect(&self, _range: NSRange, _actual: NSRangePointer) -> NSRect {
            // Candidate windows open at the view's bottom-left corner.
            let local = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
            let in_window = self.convertRect_toView(local, None);
            match self.window() {
                Some(window) => window.convertRectToScreen(in_window),
                None => in_window,
            }
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _point: NSPoint) -> NSUInteger {
            NSNotFound as NSUInteger
        }
    }
);

/// The text of an `NSString` or `NSAttributedString` AppKit passes in.
fn text_of(string: &AnyObject) -> String {
    if let Some(attributed) = string.downcast_ref::<NSAttributedString>() {
        attributed.string().to_string()
    } else if let Some(plain) = string.downcast_ref::<NSString>() {
        plain.to_string()
    } else {
        String::new()
    }
}

impl ViewerView {
    fn new(mtm: MainThreadMarker, session: ViewerSession) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(RefCell::new(ViewState {
            session: Some(session),
            ..ViewState::default()
        }));
        unsafe { msg_send![super(this), init] }
    }

    fn start_timer(&self) {
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                REFRESH_SECONDS,
                self,
                sel!(onTick:),
                None,
                true,
            )
        };
        unsafe {
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
        self.ivars().borrow_mut().timer = Some(timer);
    }

    /// Stops the timer, which keeps the view alive, and the session's threads,
    /// which release the watcher lease. Drops any click still held back.
    fn stop(&self) {
        let mut state = self.ivars().borrow_mut();
        if let Some(timer) = state.timer.take() {
            timer.invalidate();
        }
        state.session = None;
        state.clicks = ClickSequencer::default();
        state.image = None;
    }

    fn controlling(&self) -> bool {
        self.ivars()
            .borrow()
            .session
            .as_ref()
            .is_some_and(ViewerSession::controlling)
    }

    /// Picks up a new frame from the session.
    fn refresh(&self) {
        let mut state = self.ivars().borrow_mut();
        let Some(session) = state.session.as_ref() else {
            return;
        };
        let latest = session.state();
        let mut redraw = false;
        if latest.generation != state.generation
            && let Some(encoded) = latest.image.as_ref()
        {
            let data = NSData::with_bytes(encoded);
            if let Some(image) =
                NSImage::initWithData(MainThreadMarker::from(self).alloc::<NSImage>(), &data)
            {
                state.image = Some(image);
            }
            state.generation = latest.generation;
            redraw = true;
        }
        if latest.guest_size != state.guest {
            state.guest = latest.guest_size;
            redraw = true;
        }
        drop(state);
        if redraw {
            self.setNeedsDisplay(true);
        }
    }

    /// The event's position in view points and guest pixels, when it is on
    /// the guest's picture.
    fn locate(&self, event: &NSEvent) -> Option<((f64, f64), (u32, u32))> {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let size = self.bounds().size;
        let guest = self.ivars().borrow().guest?;
        let view = (point.x, point.y);
        to_guest(view, (size.width, size.height), guest).map(|mapped| (view, mapped))
    }

    fn press(&self, event: &NSEvent, button: MachineButton) {
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(self));
        }
        let press = self.locate(event).map(|(view, guest)| Press {
            view,
            guest,
            button,
        });
        let held = {
            let mut state = self.ivars().borrow_mut();
            state.press = press;
            state.clicks.press(event.clickCount())
        };
        if let Some(click) = held {
            self.send(click);
        }
    }

    fn release(&self, event: &NSEvent) {
        let Some(press) = self.ivars().borrow_mut().press.take() else {
            return;
        };
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let size = self.bounds().size;
        let view = (point.x, point.y);
        let guest = self
            .ivars()
            .borrow()
            .guest
            // A drag released past the picture ends on its nearest edge.
            .and_then(|guest| to_guest_clamped(view, (size.width, size.height), guest))
            .unwrap_or(press.guest);
        let gesture = pointer_release(
            press.view,
            view,
            press.guest,
            guest,
            press.button,
            event.clickCount(),
        );
        let requests: Vec<AgentRequest> = {
            let mut state = self.ivars().borrow_mut();
            match gesture {
                AgentRequest::Click { x, y, button, .. } => state
                    .clicks
                    .release(
                        x,
                        y,
                        button,
                        event.clickCount(),
                        Instant::now(),
                        Duration::from_secs_f64(NSEvent::doubleClickInterval()),
                    )
                    .into_iter()
                    .collect(),
                drag => state.clicks.flush().into_iter().chain([drag]).collect(),
            }
        };
        for request in requests {
            self.send(request);
        }
    }

    /// Whether the guest took a shortcut: every one while controlling, and
    /// none otherwise, so the app's own work.
    fn key_equivalent(&self, event: &NSEvent) -> bool {
        // AppKit offers shortcuts to every view of the window.
        let this: &NSResponder = self;
        let focused = self
            .window()
            .and_then(|window| window.firstResponder())
            .is_some_and(|responder| std::ptr::eq(&*responder, this));
        if !focused || !self.controlling() {
            return false;
        }
        // Shortcuts belong to the guest; other keys come back as keyDown.
        let Some(request) = direct_key(event.keyCode(), event.modifierFlags().0) else {
            return false;
        };
        self.send(request);
        true
    }

    fn forward_key(&self, event: &NSEvent) {
        let (key_code, flags) = (event.keyCode(), event.modifierFlags().0);
        let composing = !self.ivars().borrow().marked.is_empty();
        if !composing && let Some(request) = direct_key(key_code, flags) {
            self.send(request);
            return;
        }
        // Printable keys compose through AppKit, which calls back with the
        // committed text (insertText:) or a command (doCommandBySelector:).
        self.ivars().borrow_mut().command_key = named_key(key_code, flags);
        self.interpretKeyEvents(&NSArray::from_slice(&[event]));
        self.ivars().borrow_mut().command_key = None;
    }

    fn send(&self, request: AgentRequest) {
        let held = self.ivars().borrow_mut().clicks.before(&request);
        if let Some(session) = self.ivars().borrow().session.as_ref() {
            for input in held.into_iter().chain([request]) {
                session.send(input);
            }
        }
    }
}

/// A machine's live screen as an `NSView`, to embed in a window. Dropping it
/// stops the stream and releases the watcher lease.
pub struct GuestView {
    machine: String,
    view: Retained<ViewerView>,
}

impl GuestView {
    /// Starts showing `machine`. Input reaches it only while `leases` holds
    /// the person's lease on it. `None` off the main thread.
    pub fn open(socket_path: PathBuf, machine: &str, leases: HumanLeases) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let session = ViewerSession::open(socket_path, machine.to_owned(), leases);
        let view = ViewerView::new(mtm, session);
        view.start_timer();
        Some(Self {
            machine: machine.to_owned(),
            view,
        })
    }

    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// The `NSView`, alive for as long as this value.
    pub fn as_ptr(&self) -> NonNull<c_void> {
        NonNull::from(&*self.view).cast()
    }

    /// The guest's screen in pixels, once known.
    pub fn guest_size(&self) -> Option<(u32, u32)> {
        self.view.ivars().borrow().guest
    }

    /// What to say over the picture, if anything.
    pub fn status(&self) -> Option<String> {
        let state = self.view.ivars().borrow();
        let session = state.session.as_ref()?;
        status_line(&session.state(), session.controlling(), Instant::now())
    }
}

impl Drop for GuestView {
    fn drop(&mut self) {
        self.view.stop();
    }
}
