//! The app's item in the macOS menu bar, beside whatever runs the app itself.
//!
//! Performs no blocking I/O on the main thread: every broker call and token
//! write runs on [`MenuController`]'s worker.

#![allow(unsafe_code)]

use crate::{controller::MenuController, model::format_status_title};
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSCellImagePosition, NSEventMask, NSImage, NSPasteboard, NSPasteboardTypeString,
    NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{
    MainThreadMarker, NSDateFormatter, NSLocale, NSNumber, NSObject, NSRunLoop,
    NSRunLoopCommonModes, NSString, NSTimer, ns_string,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

const QUIT_CLEANUP_CAP: Duration = Duration::from_secs(5);
/// Saving a machine's memory takes far longer than letting go of it.
const QUIT_SUSPEND_CAP: Duration = Duration::from_secs(100);

/// Where the item is, for what opens under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    /// The number macOS gives the display the item was pressed on.
    pub display: u32,
    /// From the display's left edge to the middle of the item.
    pub center: f64,
    /// From the display's top edge to the bottom of the item.
    pub bottom: f64,
}

/// Told that the item was pressed. Called from AppKit, so it must only pass
/// the request on.
pub type Pressed = Box<dyn Fn(Option<Anchor>)>;

struct DelegateState {
    controller: Rc<MenuController>,
    pressed: Pressed,
    status_item: Option<Retained<NSStatusItem>>,
    timer: Option<Retained<NSTimer>>,
    last_title: String,
    quit_started_at: Option<Instant>,
}

define_class!(
    // SAFETY: Subclasses NSObject strictly on the main thread via
    // `MainThreadOnly`; `DelegateState` holds no self-referential pointers.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdVmMenuBarDelegate"]
    #[ivars = RefCell<DelegateState>]
    struct StatusBarDelegate;

    unsafe impl NSObjectProtocol for StatusBarDelegate {}

    impl StatusBarDelegate {
        #[unsafe(method(onPress:))]
        fn on_press(&self, _sender: Option<&AnyObject>) {
            let state = self.ivars().borrow();
            (state.pressed)(self.anchor(&state));
        }

        #[unsafe(method(onTick:))]
        fn on_tick(&self, _timer: &NSTimer) {
            self.sync_status_bar();
        }
    }
);

impl StatusBarDelegate {
    fn new(
        mtm: MainThreadMarker,
        controller: Rc<MenuController>,
        pressed: Pressed,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(RefCell::new(DelegateState {
            controller,
            pressed,
            status_item: None,
            timer: None,
            last_title: String::new(),
            quit_started_at: None,
        }));
        unsafe { msg_send![super(this), init] }
    }

    fn setup_status_item(&self) {
        let mtm = MainThreadMarker::from(self);
        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        status_item.setVisible(true);
        if let Some(button) = status_item.button(mtm) {
            // SAFETY: `onPress:` takes the sender AppKit passes, and the
            // delegate outlives the item, which `teardown` removes.
            unsafe {
                button.setTarget(Some(self));
                button.setAction(Some(sel!(onPress:)));
            }
            // On the way down, as a menu opens.
            button.sendActionOn(NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown);
        }

        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                0.35,
                self,
                sel!(onTick:),
                None,
                true,
            )
        };
        let run_loop = NSRunLoop::mainRunLoop();
        unsafe {
            run_loop.addTimer_forMode(&timer, NSRunLoopCommonModes);
        }

        {
            let mut state = self.ivars().borrow_mut();
            state.status_item = Some(status_item);
            state.timer = Some(timer);
        }
        self.sync_status_bar();
    }

    fn teardown(&self) {
        let mut state = self.ivars().borrow_mut();
        if let Some(timer) = state.timer.take() {
            timer.invalidate();
        }
        if let Some(item) = state.status_item.take() {
            NSStatusBar::systemStatusBar().removeStatusItem(&item);
        }
    }

    /// Where the item is now. AppKit counts up from the bottom of the first
    /// display, and this down from the top of the item's own.
    fn anchor(&self, state: &DelegateState) -> Option<Anchor> {
        let button = state
            .status_item
            .as_ref()?
            .button(MainThreadMarker::from(self))?;
        let window = button.window()?;
        let (item, screen) = (window.frame(), window.screen()?);
        let display = screen
            .deviceDescription()
            .objectForKey(ns_string!("NSScreenNumber"))?
            .downcast::<NSNumber>()
            .ok()?
            .unsignedIntValue();
        let screen = screen.frame();
        Some(Anchor {
            display,
            center: item.origin.x + item.size.width / 2. - screen.origin.x,
            bottom: screen.origin.y + screen.size.height - item.origin.y,
        })
    }

    fn sync_status_bar(&self) {
        let mtm = MainThreadMarker::from(self);
        let mut state = self.ivars().borrow_mut();
        let controller = Rc::clone(&state.controller);
        if let Some(text) = controller.take_clipboard() {
            copy_to_pasteboard(&text);
        }

        let quitting = controller.quit_requested();
        let suspending = quitting && controller.is_suspending();
        let title = if suspending {
            "Suspending…".to_owned()
        } else {
            format_status_title(&controller.snapshot())
        };
        if state.last_title != title {
            if let Some(status_item) = state.status_item.as_ref()
                && let Some(button) = status_item.button(mtm)
            {
                button.setImagePosition(NSCellImagePosition::ImageLeading);
                button.setTitle(&NSString::from_str(&format!(" {title}")));
                let symbol = if title.ends_with('!') {
                    "hand.raised.fill"
                } else {
                    "desktopcomputer"
                };
                if let Some(image) = sf_symbol(symbol, "Sheprd VM") {
                    button.setImage(Some(&image));
                }
            }
            state.last_title = title;
        }

        if !quitting {
            return;
        }
        // The main run loop keeps going while the worker lets go of its
        // leases, some of which need it.
        let started = *state.quit_started_at.get_or_insert_with(Instant::now);
        drop(state);
        let cap = if suspending {
            QUIT_SUSPEND_CAP
        } else {
            QUIT_CLEANUP_CAP
        };
        if controller.is_finished() || started.elapsed() >= cap {
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    }
}

fn sf_symbol(name: &str, description: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(description)),
    )?;
    image.setTemplate(true);
    Some(image)
}

fn copy_to_pasteboard(text: &str) {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let ns_text = NSString::from_str(text);
    let _ = unsafe { pasteboard.setString_forType(&ns_text, NSPasteboardTypeString) };
}

/// The app's item in the menu bar, there until this value is dropped. Also
/// quits the app once the worker has let go of its leases.
pub struct StatusBar(Retained<StatusBarDelegate>);

impl StatusBar {
    /// Adds the item to the running app. `None` off the main thread.
    pub fn install(controller: Rc<MenuController>, pressed: Pressed) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let delegate = StatusBarDelegate::new(mtm, controller, pressed);
        delegate.setup_status_item();
        Some(Self(delegate))
    }
}

impl Drop for StatusBar {
    fn drop(&mut self) {
        self.0.teardown();
    }
}

/// Whether the person's clock says 5:05 PM rather than 17:05.
pub fn uses_twelve_hour_clock() -> bool {
    let template = NSString::from_str("j");
    let locale = NSLocale::currentLocale();
    NSDateFormatter::dateFormatFromTemplate_options_locale(&template, 0, Some(&locale))
        .is_some_and(|format| format.to_string().contains('a'))
}
