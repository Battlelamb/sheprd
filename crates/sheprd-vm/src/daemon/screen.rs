//! A machine's screen, read for the apps that show it.
//!
//! Only Apple's view draws a machine, and only in the process that runs it.
//! So the view lives here, in a window that never shows, and the apps get the
//! surface it was given for each frame. The view also turns AppKit's events
//! into the guest's, so [`super::input`] posts to it.
//!
//! Where the view keeps that surface (`contents` of its first subview's
//! layer) and the guest's cursor (`cursor` of that subview) is not
//! documented. A macOS that moves them leaves a machine's tab black, with
//! [`Screen::open`] saying so in the log; the machine and its agent go on.
#![allow(unsafe_code)]

use super::{drew, find, send_cursor};
use crate::{protocol::Event, xpc};
use objc2::{
    DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{NSBackingStoreType, NSCursor, NSView, NSWindow, NSWindowStyleMask};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSActivityOptions, NSDictionary, NSKeyValueObservingOptions,
    NSObjectNSKeyValueObserverRegistration as _, NSProcessInfo, NSString, ns_string,
};
use objc2_virtualization::{VZVirtualMachine, VZVirtualMachineView};
use std::ffi::c_void;

define_class!(
    /// Hears the view take a new frame or cursor.
    // SAFETY: NSObject may be subclassed on the main thread, which
    // `MainThreadOnly` holds every use to, and `Observer` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdVmObserver"]
    #[ivars = String]
    struct Observer;

    unsafe impl NSObjectProtocol for Observer {}

    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(
            &self,
            key: Option<&NSString>,
            _: Option<&AnyObject>,
            _: Option<&NSDictionary>,
            _: *mut c_void,
        ) {
            let name = self.ivars().clone();
            // After the view is done with the change it is in the middle of.
            if key.is_some_and(|key| key == ns_string!("cursor")) {
                xpc::after(std::time::Duration::ZERO, move || {
                    if let Some(machine) = find(&name) {
                        send_cursor(&machine, None);
                    }
                });
            } else {
                xpc::after(std::time::Duration::ZERO, move || drew(&name));
            }
        }
    }
);

pub(super) struct Screen {
    pub(super) window: Retained<NSWindow>,
    pub(super) view: Retained<VZVirtualMachineView>,
    picture: Retained<NSView>,
    layer: Retained<AnyObject>,
    observer: Retained<Observer>,
    has_cursor: bool,
    /// Keeps macOS from napping a process with no window on screen.
    activity: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Screen {
    /// Starts drawing `vm`, or `None` where the view is not built as this
    /// knows it.
    pub(super) fn open(vm: &VZVirtualMachine, name: &str, size: CGSize) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let frame = CGRect::new(CGPoint::ZERO, size);
        // SAFETY: the window and the view are made and used on the main
        // thread, which is the machine's queue. The window is kept past its
        // closing, as `Retained` owns it.
        let (window, view) = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            let view = VZVirtualMachineView::new(mtm);
            view.setFrame(frame);
            view.setCapturesSystemKeys(false);
            view.setVirtualMachine(Some(vm));
            window.setContentView(Some(&view));
            view.layoutSubtreeIfNeeded();
            (window, view)
        };
        let picture = view.subviews().firstObject()?;
        // SAFETY: an NSView property, null or a layer.
        let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*picture, layer] };
        let layer = layer?;
        let observer = Observer::alloc(mtm).set_ivars(name.to_owned());
        // SAFETY: NSObject's initializer, on an instance with its ivars set.
        let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
        let has_cursor = picture.respondsToSelector(sel!(cursor))
            && picture.respondsToSelector(sel!(setCursor:));
        // SAFETY: both are observed on the main thread, and `Drop` ends it
        // before either goes.
        unsafe {
            let () = msg_send![
                &*layer,
                addObserver: &*observer,
                forKeyPath: ns_string!("contents"),
                options: NSKeyValueObservingOptions::empty(),
                context: std::ptr::null_mut::<c_void>()
            ];
            if has_cursor {
                picture.addObserver_forKeyPath_options_context(
                    &observer,
                    ns_string!("cursor"),
                    NSKeyValueObservingOptions::empty(),
                    std::ptr::null_mut(),
                );
            }
        }
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                | NSActivityOptions::LatencyCritical,
            ns_string!("A virtual machine is on screen"),
        );
        Some(Self {
            window,
            view,
            picture,
            layer,
            observer,
            has_cursor,
            activity,
        })
    }

    /// What the machine last drew. The view takes the size of it, so a place
    /// on the view is the same place on the guest's screen.
    pub(super) fn surface(&self) -> Option<Retained<AnyObject>> {
        // SAFETY: a CALayer property, null or any object.
        let surface: Option<Retained<AnyObject>> = unsafe { msg_send![&*self.layer, contents] };
        let surface = surface.filter(|surface| xpc::is_surface(surface))?;
        // SAFETY: an IOSurface, whose class has both.
        let (width, height): (isize, isize) =
            unsafe { (msg_send![&*surface, width], msg_send![&*surface, height]) };
        let size = CGSize::new(width as f64, height as f64);
        if width > 0 && height > 0 && self.view.frame().size != size {
            self.window.setContentSize(size);
        }
        Some(surface)
    }

    /// The guest's cursor, and its picture unless the guest draws its own.
    pub(super) fn cursor(&self, name: &str) -> Option<(Event, Option<Vec<u8>>)> {
        if !self.has_cursor {
            return None;
        }
        // SAFETY: the view has the property, which holds null or a cursor.
        let cursor: Option<Retained<AnyObject>> = unsafe { msg_send![&*self.picture, cursor] };
        let cursor = cursor.and_then(|cursor| cursor.downcast::<NSCursor>().ok());
        let across = self.view.frame().size.width.max(1.);
        let (size, hot, picture) = match &cursor {
            Some(cursor) => {
                let image = cursor.image();
                let picture = image.TIFFRepresentation().map(|data| data.to_vec());
                (image.size(), cursor.hotSpot(), picture)
            }
            None => (CGSize::ZERO, CGPoint::ZERO, None),
        };
        let event = Event::Cursor {
            name: name.to_owned(),
            width: size.width / across,
            height: size.height / across,
            hot_x: hot.x / across,
            hot_y: hot.y / across,
        };
        Some((event, picture))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: undoes what `open` did, on the main thread.
        unsafe {
            let () = msg_send![
                &*self.layer,
                removeObserver: &*self.observer,
                forKeyPath: ns_string!("contents")
            ];
            if self.has_cursor {
                self.picture
                    .removeObserver_forKeyPath(&self.observer, ns_string!("cursor"));
            }
            self.view.setVirtualMachine(None);
            NSProcessInfo::processInfo().endActivity(&self.activity);
        }
        self.window.close();
    }
}
