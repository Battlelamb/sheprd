//! A machine's screen in an app. The service draws the machine and sends each
//! frame as a shared surface, which this view's layer shows as it is; what
//! the user does here goes back to the service, which posts it to the guest.
//! Nothing in the guest takes part, so it works before one is set up.
#![allow(unsafe_code)]

use crate::protocol::{Button, Event, Gesture, Input, Pointer, Request, screen_size};
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, class, define_class,
    msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol},
};
use objc2_app_kit::{
    NSCursor, NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSResponder, NSTrackingArea,
    NSTrackingAreaOptions, NSView,
};
use objc2_core_graphics::CGEvent;
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, ns_string};
use std::cell::{Cell, RefCell};

/// The guest's cursor, as the service describes it. Its size follows the
/// picture's, so the host's cursor is made anew when that changes.
struct Shape {
    picture: Vec<u8>,
    /// Fractions of the screen's width.
    size: NSSize,
    hot: NSPoint,
    /// The last one made, and the width of the picture it was made for.
    made: RefCell<Option<(f64, Retained<NSCursor>)>>,
}

impl Shape {
    /// The cursor for a picture `across` points wide.
    fn cursor(&self, across: f64) -> Option<Retained<NSCursor>> {
        if let Some((width, cursor)) = &*self.made.borrow()
            && *width == across
        {
            return Some(cursor.clone());
        }
        if across <= 0. || self.size.width <= 0. || self.size.height <= 0. {
            return None;
        }
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&self.picture))?;
        image.setSize(NSSize::new(
            self.size.width * across,
            self.size.height * across,
        ));
        let hot = NSPoint::new(self.hot.x * across, self.hot.y * across);
        let cursor = NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &image, hot);
        self.made.replace(Some((across, cursor.clone())));
        Some(cursor)
    }
}

/// The app a view is part of.
pub trait Host {
    /// Sends the service what needs no answer.
    fn send(&self, request: &Request);

    /// The user pressed a key or a button, scrolled, or gave the view the
    /// keyboard.
    fn touched(&self) {}

    /// Whether what the user does may reach the guest now.
    fn may_drive(&self) -> bool {
        true
    }

    /// Whether the guest gets every shortcut, the app's own too.
    fn takes_shortcuts(&self) -> bool {
        false
    }
}

pub struct Ivars {
    name: String,
    host: Box<dyn Host>,
    /// Whether the guest was told it has the keyboard.
    focused: Cell<bool>,
    /// The buttons the guest holds down.
    held: Cell<u8>,
    /// Whether the guest's screen follows this view's size.
    fit: Cell<bool>,
    /// Whether the service has the machine, so input reaches it.
    attached: Cell<bool>,
    /// The guest's screen, in its pixels, once a frame came.
    screen: Cell<Option<NSSize>>,
    /// The size last asked of the guest.
    asked: Cell<(u16, u16)>,
    cursor: RefCell<Option<Shape>>,
    hovered: Cell<bool>,
}

define_class!(
    // SAFETY: NSView may be subclassed on the main thread, which
    // `MainThreadOnly` holds every use to, and `MachineView` has no `Drop`.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdMachineView"]
    #[ivars = Ivars]
    pub struct MachineView;

    unsafe impl NSObjectProtocol for MachineView {}

    impl MachineView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            self.ivars().host.touched();
            // The window names the view its first responder only after this.
            self.take_focus();
            true
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            self.lose_focus();
            true
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: NSView's own method, with its own argument.
            unsafe {
                let () = msg_send![super(self), setFrameSize: size];
            }
            self.ask_size();
            self.refresh_cursor();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            self.ask_size();
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            // SAFETY: NSView's own method.
            unsafe {
                let () = msg_send![super(self), updateTrackingAreas];
            }
            if !self.trackingAreas().is_empty() {
                return;
            }
            // SAFETY: the view owns the area, whose owner it is, and both
            // live on the main thread.
            unsafe {
                let area = NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    NSRect::ZERO,
                    NSTrackingAreaOptions::MouseMoved
                        | NSTrackingAreaOptions::MouseEnteredAndExited
                        | NSTrackingAreaOptions::CursorUpdate
                        | NSTrackingAreaOptions::ActiveInKeyWindow
                        | NSTrackingAreaOptions::InVisibleRect,
                    Some(self),
                    None,
                );
                self.addTrackingArea(&area);
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.ivars().host.touched();
            self.key(event, true);
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> bool {
            self.shortcut(event)
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &NSEvent) {
            self.key(event, false);
        }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            self.input(Input::Modifiers {
                code: event.keyCode(),
                modifiers: event.modifierFlags().0,
            });
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _: &NSEvent) {
            self.ivars().hovered.set(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _: &NSEvent) {
            self.ivars().hovered.set(false);
            NSCursor::arrowCursor().set();
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _: &NSEvent) {
            self.set_cursor();
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.set_cursor();
            self.pointer(event, Pointer::Moved);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().host.touched();
            self.pointer(event, Pointer::Down(Button::Left));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.pointer(event, Pointer::Up(Button::Left));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.pointer(event, Pointer::Dragged(Button::Left));
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.ivars().host.touched();
            self.pointer(event, Pointer::Down(Button::Right));
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.pointer(event, Pointer::Up(Button::Right));
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            self.pointer(event, Pointer::Dragged(Button::Right));
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            self.ivars().host.touched();
            self.pointer(event, Pointer::Down(Button::Other));
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            self.pointer(event, Pointer::Up(Button::Other));
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            self.pointer(event, Pointer::Dragged(Button::Other));
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            if !self.ivars().host.may_drive() {
                // Looking on, a scroll moves the page the screen is part of.
                // SAFETY: NSView's own method, with its own argument.
                unsafe {
                    let () = msg_send![super(self), scrollWheel: event];
                }
                return;
            }
            self.ivars().host.touched();
            self.gesture(event, Gesture::Scroll);
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, event: &NSEvent) {
            self.gesture(event, Gesture::Magnify);
        }

        #[unsafe(method(rotateWithEvent:))]
        fn rotate(&self, event: &NSEvent) {
            self.gesture(event, Gesture::Rotate);
        }

        #[unsafe(method(smartMagnifyWithEvent:))]
        fn smart_magnify(&self, event: &NSEvent) {
            self.gesture(event, Gesture::SmartMagnify);
        }
    }
);

impl MachineView {
    /// An empty view for machine `name`, or `None` off the main thread.
    pub fn new(name: String, host: Box<dyn Host>) -> Option<Retained<Self>> {
        let mtm = MainThreadMarker::new()?;
        let this = Self::alloc(mtm).set_ivars(Ivars {
            name,
            host,
            focused: Cell::default(),
            held: Cell::default(),
            fit: Cell::new(false),
            attached: Cell::default(),
            screen: Cell::default(),
            asked: Cell::default(),
            cursor: RefCell::default(),
            hovered: Cell::default(),
        });
        // SAFETY: NSView's designated initializer, on an instance with its
        // ivars set. The layer is the view's own rather than one AppKit draws
        // into, so nothing but `show` replaces its contents.
        unsafe {
            let this: Retained<Self> = msg_send![super(this), initWithFrame: NSRect::ZERO];
            let layer: Retained<AnyObject> = msg_send![class!(CALayer), layer];
            // A guest leaves the alpha of its frames unset.
            let () = msg_send![&*layer, setOpaque: true];
            let () = msg_send![&*layer, setContentsGravity: ns_string!("resizeAspect")];
            let () = msg_send![&*this, setLayer: &*layer];
            this.setWantsLayer(true);
            Some(this)
        }
    }

    /// Shows the machine, which the service has by now.
    pub fn attach(&self, fit: bool) {
        let ivars = self.ivars();
        ivars.fit.set(fit);
        ivars.asked.take();
        ivars.attached.set(true);
        ivars.host.send(&Request::Watch {
            name: ivars.name.clone(),
        });
        self.ask_size();
    }

    /// Empties the view: its machine ended.
    pub fn detach(&self) {
        let ivars = self.ivars();
        ivars.fit.set(false);
        ivars.attached.set(false);
        ivars.focused.set(false);
        ivars.held.set(0);
        ivars.screen.take();
        ivars.cursor.take();
        self.set_contents(None);
    }

    /// Shows `surface`, the guest's latest frame.
    pub fn show(&self, surface: &AnyObject) {
        // SAFETY: an `IOSurface`, as the service sends, has both.
        let (width, height): (isize, isize) =
            unsafe { (msg_send![surface, width], msg_send![surface, height]) };
        let screen = Some(NSSize::new(width as f64, height as f64));
        let resized = self.ivars().screen.replace(screen) != screen;
        self.set_contents(Some(surface));
        if resized {
            self.refresh_cursor();
        }
    }

    fn set_contents(&self, contents: Option<&AnyObject>) {
        // SAFETY: the view's own layer, on the main thread, shows surfaces.
        // Unwrapped in a transaction it would fade from frame to frame.
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![self, layer];
            let Some(layer) = layer else {
                return;
            };
            let transaction = class!(CATransaction);
            let () = msg_send![transaction, begin];
            let () = msg_send![transaction, setDisableActions: true];
            let () = msg_send![&*layer, setContents: contents];
            let () = msg_send![transaction, commit];
        }
    }

    /// Takes the guest's cursor, or the arrow where `picture` is missing.
    pub fn take_cursor(&self, event: &Event, picture: Option<&[u8]>) {
        let Event::Cursor {
            width,
            height,
            hot_x,
            hot_y,
            ..
        } = event
        else {
            return;
        };
        let shape = picture.map(|picture| Shape {
            picture: picture.to_vec(),
            size: NSSize::new(*width, *height),
            hot: NSPoint::new(*hot_x, *hot_y),
            made: RefCell::default(),
        });
        self.ivars().cursor.replace(shape);
        self.refresh_cursor();
    }

    /// Shows the cursor as it is now, if the pointer is here.
    fn refresh_cursor(&self) {
        if self.ivars().hovered.get() {
            self.set_cursor();
        }
    }

    fn set_cursor(&self) {
        let across = self.picture().size.width;
        let shape = self.ivars().cursor.borrow();
        match shape.as_ref().and_then(|shape| shape.cursor(across)) {
            Some(cursor) => cursor.set(),
            None => NSCursor::arrowCursor().set(),
        }
    }

    /// Where the guest's screen draws in the view.
    fn picture(&self) -> NSRect {
        let bounds = self.bounds();
        self.ivars()
            .screen
            .get()
            .map_or(bounds, |screen| fitted(screen, bounds.size))
    }

    /// Gives a guest that follows its tab the view's size, in pixels.
    fn ask_size(&self) {
        let ivars = self.ivars();
        let size = self.bounds().size;
        let Some(window) = self.window().filter(|_| ivars.fit.get()) else {
            return;
        };
        // A page that has not been laid out yet has no size.
        if size.width < 1. || size.height < 1. {
            return;
        }
        let scale = window.backingScaleFactor();
        let asked = screen_size(size.width * scale, size.height * scale);
        if ivars.asked.replace(asked) != asked {
            ivars.host.send(&Request::Resize {
                name: ivars.name.clone(),
                width: asked.0,
                height: asked.1,
                retina: scale > 1.,
            });
        }
    }

    /// The guest's screen in pixels, once a frame came.
    pub fn screen(&self) -> Option<(u32, u32)> {
        let screen = self.ivars().screen.get()?;
        Some((screen.width as u32, screen.height as u32))
    }

    /// Whether what is typed goes to this view.
    fn has_keyboard(&self) -> bool {
        let this: &NSResponder = self;
        self.window().is_some_and(|window| {
            window.isKeyWindow()
                && window
                    .firstResponder()
                    .is_some_and(|first| std::ptr::eq(&*first, this))
        })
    }

    /// Tells the guest whether it has the keyboard, once that has changed:
    /// the user may start or stop driving without a click. Losing it lets go
    /// of every key the guest holds.
    pub fn settle_focus(&self) {
        if self.ivars().host.may_drive() && self.has_keyboard() {
            self.take_focus();
        } else {
            self.lose_focus();
        }
    }

    /// Lets go of the guest's keyboard, for a view that is about to go.
    pub fn let_go(&self) {
        self.lose_focus();
    }

    fn take_focus(&self) {
        let ivars = self.ivars();
        if ivars.host.may_drive() && ivars.attached.get() && !ivars.focused.replace(true) {
            self.post(Input::Focus { focused: true });
        }
    }

    fn lose_focus(&self) {
        if self.ivars().focused.replace(false) {
            self.post(Input::Focus { focused: false });
        }
    }

    fn input(&self, input: Input) {
        if self.ivars().host.may_drive() {
            self.settle_focus();
            self.post(input);
        }
    }

    fn post(&self, input: Input) {
        // Before the first frame too: a guest whose display sleeps sends none
        // until something wakes it.
        if self.ivars().attached.get() {
            self.ivars().host.send(&Request::Input {
                name: self.ivars().name.clone(),
                input,
            });
        }
    }

    /// Whether the guest took a shortcut. AppKit offers them to every view of
    /// the window.
    fn shortcut(&self, event: &NSEvent) -> bool {
        let host = &self.ivars().host;
        let flags = event.modifierFlags();
        if !flags.contains(NSEventModifierFlags::Command)
            || event.r#type() != NSEventType::KeyDown
            || !host.takes_shortcuts()
            || !host.may_drive()
            || !self.has_keyboard()
        {
            return false;
        }
        host.touched();
        self.key(event, true);
        // AppKit sends no key up while Command is held.
        self.key(event, false);
        true
    }

    fn key(&self, event: &NSEvent, down: bool) {
        let text = |text: Option<Retained<objc2_foundation::NSString>>| {
            text.map(|text| text.to_string()).unwrap_or_default()
        };
        self.input(Input::Key {
            down,
            code: event.keyCode(),
            modifiers: event.modifierFlags().0,
            characters: text(event.characters()),
            plain: text(event.charactersIgnoringModifiers()),
            repeat: event.isARepeat(),
        });
    }

    /// Where `event` is on the guest's screen.
    fn place(&self, event: &NSEvent) -> (f64, f64) {
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        within(at, self.picture())
    }

    fn pointer(&self, event: &NSEvent, pointer: Pointer) {
        let ivars = self.ivars();
        let (x, y) = self.place(event);
        let held = ivars.held.get();
        let send = match pointer {
            Pointer::Moved => ivars.host.may_drive(),
            Pointer::Down(button) => {
                let may = ivars.host.may_drive();
                if may {
                    ivars.held.set(held | bit(button));
                }
                may
            }
            Pointer::Dragged(button) => held & bit(button) != 0 && ivars.host.may_drive(),
            // Whoever drives now, the guest must not go on holding it.
            Pointer::Up(button) => {
                ivars.held.set(held & !bit(button));
                held & bit(button) != 0
            }
        };
        if !send {
            return;
        }
        self.settle_focus();
        self.post(Input::Pointer {
            pointer,
            x,
            y,
            modifiers: event.modifierFlags().0,
            // Only a button's event has a count.
            clicks: match pointer {
                Pointer::Down(_) | Pointer::Up(_) => event.clickCount(),
                Pointer::Moved | Pointer::Dragged(_) => 0,
            },
        });
    }

    fn gesture(&self, event: &NSEvent, gesture: Gesture) {
        let (x, y) = self.place(event);
        let event = event
            .CGEvent()
            .and_then(|event| CGEvent::new_data(None, Some(&event)));
        if let Some(event) = event {
            self.input(Input::Gesture {
                gesture,
                x,
                y,
                event: event.to_vec(),
            });
        }
    }
}

fn bit(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Right => 2,
        Button::Other => 4,
    }
}

/// `screen` as large as fits in `room`, centred, as its layer draws it.
fn fitted(screen: NSSize, room: NSSize) -> NSRect {
    if screen.width <= 0. || screen.height <= 0. {
        return NSRect::new(NSPoint::ZERO, room);
    }
    let scale = (room.width / screen.width).min(room.height / screen.height);
    let size = NSSize::new(screen.width * scale, screen.height * scale);
    let origin = NSPoint::new(
        (room.width - size.width) / 2.,
        (room.height - size.height) / 2.,
    );
    NSRect::new(origin, size)
}

/// `at` as fractions of `picture`, from its bottom left. A drag that leaves
/// it stays at its edge.
fn within(at: NSPoint, picture: NSRect) -> (f64, f64) {
    let part = |at: f64, start: f64, length: f64| {
        if length > 0. {
            ((at - start) / length).clamp(0., 1.)
        } else {
            0.
        }
    };
    (
        part(at.x, picture.origin.x, picture.size.width),
        part(at.y, picture.origin.y, picture.size.height),
    )
}

#[cfg(test)]
mod tests;
