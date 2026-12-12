//! Low-latency macOS Metal frame delivery for GPUI windows.
//!
//! Since GPUI 0.3.0 its windows no longer use `CAMetalDisplayLink`: a
//! `CADisplayLink` paces them and each frame is presented at once, so this hook
//! finds none of them. It stays until typing latency is measured again on a Mac;
//! what follows is why it was added.
//!
//! GPUI's `gpui-pre` snapshots created each window's frame source via
//! `-[CAMetalDisplayLink initWithMetalLayer:]`. Even with
//! `preferredFrameLatency = 1.0`, Apple's `CAMetalDisplayLink` only delivers
//! drawables on its periodic phase boundary (adding ~0–16.7 ms wait at 60 Hz)
//! and stamps each drawable with a future `targetPresentationTimestamp` (adding
//! another ~1 frame of presentation hold).
//!
//! For GPUI's own `GPUIView` metal layers, this hook replaces the
//! `CAMetalDisplayLink` instance returned by `initWithMetalLayer:` with
//! `SheprdDirectMetalLink`, which:
//! - Leaves `CAMetalLayer` unattached to `CAMetalDisplayLink` and sets
//!   `displaySyncEnabled = NO` so `[layer nextDrawable]` + `presentDrawable:`
//!   targets the very next WindowServer vsync (matching Ghostty / Rex).
//! - Delivers the first frame after an idle wake (or after at least one display
//!   refresh has elapsed) immediately on `kCFRunLoopBeforeWaiting` (order 0,
//!   before CoreAnimation's transaction commit), eliminating the idle-to-draw
//!   vsync wait.
//! - Paces continuous back-to-back frames (scrolling, animations, high-rate
//!   output) on the view's native `CADisplayLink` so 60 Hz / 120 Hz ProMotion
//!   stays smooth without spinning CPU or exhausting drawables.
//! - Falls back to Apple's `CAMetalDisplayLink` (configured with
//!   `preferredFrameLatency = 1.0` and `displaySyncEnabled = NO`) for any
//!   non-GPUI `CAMetalLayer` (e.g., WebKit or system views).
#![allow(unsafe_code)]

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, ffi, msg_send,
    rc::{Retained, Weak, autoreleasepool},
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel,
};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSInteger, NSObject, NSObjectProtocol};
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr,
    sync::{
        Once,
        atomic::{AtomicPtr, Ordering},
    },
    time::{Duration, Instant},
};

type InitWithMetalLayerFn =
    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> *mut AnyObject;

type CFRunLoopRef = *mut c_void;
type CFRunLoopObserverRef = *mut c_void;
type CFRunLoopMode = *const c_void;
type CFOptionFlags = usize;
type CFIndex = isize;

const K_CF_RUN_LOOP_BEFORE_WAITING: CFOptionFlags = 1 << 5;
const DEFAULT_FRAME_PERIOD: Duration = Duration::from_nanos(16_666_667);
const MIN_FRAME_PERIOD: Duration = Duration::from_millis(2);
const MAX_FRAME_PERIOD: Duration = Duration::from_millis(34);

#[repr(C)]
struct CFRunLoopObserverContext {
    version: CFIndex,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    copy_description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
}

type CFRunLoopObserverCallBack = unsafe extern "C" fn(
    observer: CFRunLoopObserverRef,
    activity: CFOptionFlags,
    info: *mut c_void,
);

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFRunLoopMode;
    fn CFRunLoopGetMain() -> CFRunLoopRef;
    fn CFRunLoopObserverCreate(
        allocator: *const c_void,
        activities: CFOptionFlags,
        repeats: u8,
        order: CFIndex,
        callout: CFRunLoopObserverCallBack,
        context: *mut CFRunLoopObserverContext,
    ) -> CFRunLoopObserverRef;
    fn CFRunLoopAddObserver(rl: CFRunLoopRef, observer: CFRunLoopObserverRef, mode: CFRunLoopMode);
    fn CFRunLoopRemoveObserver(
        rl: CFRunLoopRef,
        observer: CFRunLoopObserverRef,
        mode: CFRunLoopMode,
    );
    fn CFRunLoopObserverInvalidate(observer: CFRunLoopObserverRef);
    fn CFRunLoopWakeUp(rl: CFRunLoopRef);
    fn CFRelease(cf: *const c_void);
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    fn CACurrentMediaTime() -> f64;
}

static INSTALL: Once = Once::new();
static ORIG_INIT: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

struct UpdateIvars {
    drawable: Retained<AnyObject>,
    target_timestamp: f64,
    target_presentation_timestamp: f64,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = UpdateIvars]
    struct SheprdDirectMetalUpdate;

    unsafe impl NSObjectProtocol for SheprdDirectMetalUpdate {}

    impl SheprdDirectMetalUpdate {
        #[unsafe(method(drawable))]
        fn drawable(&self) -> *mut AnyObject {
            Retained::autorelease_return(self.ivars().drawable.clone())
        }

        #[unsafe(method(targetTimestamp))]
        fn target_timestamp(&self) -> f64 {
            self.ivars().target_timestamp
        }

        #[unsafe(method(targetPresentationTimestamp))]
        fn target_presentation_timestamp(&self) -> f64 {
            self.ivars().target_presentation_timestamp
        }
    }
);

impl SheprdDirectMetalUpdate {
    fn new(
        mtm: MainThreadMarker,
        drawable: Retained<AnyObject>,
        target_timestamp: f64,
        target_presentation_timestamp: f64,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(UpdateIvars {
            drawable,
            target_timestamp,
            target_presentation_timestamp,
        });
        // SAFETY: `NSObject`'s `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

struct VsyncTargetIvars {
    link: Weak<SheprdDirectMetalLink>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = VsyncTargetIvars]
    struct SheprdVsyncTarget;

    unsafe impl NSObjectProtocol for SheprdVsyncTarget {}

    impl SheprdVsyncTarget {
        #[unsafe(method(onVsyncTick:))]
        fn on_vsync_tick(&self, display_link: *mut AnyObject) {
            if let Some(link) = self.ivars().link.load() {
                link.handle_vsync_tick(display_link);
            } else if !display_link.is_null() {
                // SAFETY: `display_link` is the live `CADisplayLink` invoking us.
                let _: () = unsafe { msg_send![display_link, invalidate] };
            }
        }
    }
);

impl SheprdVsyncTarget {
    fn new(mtm: MainThreadMarker, link: &SheprdDirectMetalLink) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(VsyncTargetIvars {
            link: Weak::from_retained(&link.retain()),
        });
        // SAFETY: `NSObject`'s `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

struct DirectLinkState {
    layer: Retained<AnyObject>,
    view: Option<Weak<AnyObject>>,
    delegate: Option<Weak<AnyObject>>,
    vsync_link: Option<Retained<AnyObject>>,
    before_waiting_observer: CFRunLoopObserverRef,
    paused: bool,
    attached: bool,
    invalidated: bool,
    immediate_armed: bool,
    fallback_timer_armed: bool,
    in_delivery: bool,
    last_frame_at: Option<Instant>,
    frame_period: Duration,
    preferred_frame_latency: f32,
}

impl DirectLinkState {
    fn immediate_threshold(&self) -> Duration {
        // Fire immediately if at least 85% of one display refresh has elapsed
        // since the last frame; continuous scrolling/animations stay vsync-paced.
        self.frame_period.mul_f64(0.85)
    }

    fn set_vsync_paused(&self, paused: bool) {
        if let Some(vsync) = &self.vsync_link {
            // SAFETY: `vsync` is a live `CADisplayLink` on the main thread.
            let _: () = unsafe { msg_send![&**vsync, setPaused: Bool::new(paused)] };
        }
    }

    fn teardown(&mut self) {
        self.invalidated = true;
        self.paused = true;
        self.immediate_armed = false;
        self.fallback_timer_armed = false;
        self.delegate = None;
        if let Some(vsync) = self.vsync_link.take() {
            // SAFETY: `vsync` is a live `CADisplayLink` on the main thread.
            let _: () = unsafe { msg_send![&*vsync, invalidate] };
        }
        if !self.before_waiting_observer.is_null() {
            let observer = self.before_waiting_observer;
            self.before_waiting_observer = ptr::null_mut();
            // SAFETY: `observer` was created via `CFRunLoopObserverCreate` and
            // added to the main run loop in `kCFRunLoopCommonModes`.
            unsafe {
                CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, kCFRunLoopCommonModes);
                CFRunLoopObserverInvalidate(observer);
                CFRelease(observer);
            }
        }
    }
}

impl Drop for DirectLinkState {
    fn drop(&mut self) {
        self.teardown();
    }
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<DirectLinkState>]
    struct SheprdDirectMetalLink;

    unsafe impl NSObjectProtocol for SheprdDirectMetalLink {}

    impl SheprdDirectMetalLink {
        #[unsafe(method(delegate))]
        fn delegate(&self) -> *mut AnyObject {
            let delegate = self
                .ivars()
                .borrow()
                .delegate
                .as_ref()
                .and_then(Weak::load);
            delegate.map_or(ptr::null_mut(), Retained::autorelease_return)
        }

        #[unsafe(method(setDelegate:))]
        fn set_delegate(&self, delegate: *mut AnyObject) {
            let weak = if delegate.is_null() {
                None
            } else {
                // SAFETY: `delegate` is a valid ObjC object passed by the caller.
                unsafe { Retained::retain(delegate) }.map(|r| Weak::from_retained(&r))
            };
            self.ivars().borrow_mut().delegate = weak;
        }

        #[unsafe(method(addToRunLoop:forMode:))]
        fn add_to_run_loop(&self, run_loop: *mut AnyObject, mode: *mut AnyObject) {
            let mtm = MainThreadMarker::from(self);
            let mut state = self.ivars().borrow_mut();
            if state.invalidated || state.attached {
                return;
            }
            state.attached = true;

            if state.before_waiting_observer.is_null() {
                let weak_box = Box::new(Weak::from_retained(&self.retain()));
                let mut context = CFRunLoopObserverContext {
                    version: 0,
                    info: Box::into_raw(weak_box).cast::<c_void>(),
                    retain: None,
                    release: Some(release_weak_link),
                    copy_description: None,
                };
                // Order 0 runs before CoreAnimation's transaction commit (order 2_000_000)
                // so Metal presentation lands in the same run-loop turn.
                // SAFETY: `context.info` is owned by the observer and freed by `release_weak_link`.
                let observer = unsafe {
                    CFRunLoopObserverCreate(
                        ptr::null(),
                        K_CF_RUN_LOOP_BEFORE_WAITING,
                        1,
                        0,
                        before_waiting_callback,
                        &mut context,
                    )
                };
                if !observer.is_null() {
                    // SAFETY: Called on main thread; `kCFRunLoopCommonModes` is a CF constant.
                    unsafe {
                        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, kCFRunLoopCommonModes);
                    }
                    state.before_waiting_observer = observer;
                } else {
                    // SAFETY: Observer creation failed, reclaim the leaked box.
                    unsafe { drop(Box::from_raw(context.info.cast::<Weak<Self>>())) };
                }
            }

            if state.vsync_link.is_none()
                && !run_loop.is_null()
                && !mode.is_null()
                && let Some(view) = state.view.as_ref().and_then(Weak::load)
            {
                let target = SheprdVsyncTarget::new(mtm, self);
                // SAFETY: `view` is a live `NSView` (`GPUIView`) on the main thread.
                let responds: Bool = unsafe {
                    msg_send![
                        &*view,
                        respondsToSelector: sel!(displayLinkWithTarget:selector:)
                    ]
                };
                if responds.as_bool() {
                    // SAFETY: Public macOS 14+ `NSView` API returning a `CADisplayLink`.
                    let vsync: Option<Retained<AnyObject>> = unsafe {
                        msg_send![
                            &*view,
                            displayLinkWithTarget: &*target,
                            selector: sel!(onVsyncTick:)
                        ]
                    };
                    if let Some(vsync) = vsync {
                        // SAFETY: `vsync` is a live `CADisplayLink` on the main thread.
                        unsafe {
                            let _: () = msg_send![&*vsync, setPaused: Bool::YES];
                            let _: () = msg_send![&*vsync, addToRunLoop: run_loop, forMode: mode];
                        }
                        state.vsync_link = Some(vsync);
                    }
                }
            }

            if !state.paused {
                state.immediate_armed = true;
                // SAFETY: Waking the main run loop is always safe.
                unsafe { CFRunLoopWakeUp(CFRunLoopGetMain()) };
            }
        }

        #[unsafe(method(removeFromRunLoop:forMode:))]
        fn remove_from_run_loop(&self, run_loop: *mut AnyObject, mode: *mut AnyObject) {
            let mut state = self.ivars().borrow_mut();
            if let Some(vsync) = &state.vsync_link
                && !run_loop.is_null()
                && !mode.is_null()
            {
                // SAFETY: `vsync` is a live `CADisplayLink` on the main thread.
                let _: () = unsafe { msg_send![&**vsync, removeFromRunLoop: run_loop, forMode: mode] };
            }
            state.attached = false;
            state.immediate_armed = false;
        }

        #[unsafe(method(isPaused))]
        fn is_paused(&self) -> Bool {
            Bool::new(self.ivars().borrow().paused)
        }

        #[unsafe(method(setPaused:))]
        fn set_paused(&self, paused: Bool) {
            let paused = paused.as_bool();
            let mut state = self.ivars().borrow_mut();
            if state.invalidated {
                return;
            }
            let was_paused = state.paused;
            state.paused = paused;
            if paused {
                state.immediate_armed = false;
                state.set_vsync_paused(true);
                return;
            }
            if !state.attached || state.in_delivery {
                return;
            }
            let threshold = state.immediate_threshold();
            let should_fire_immediately =
                was_paused || state.last_frame_at.is_none_or(|t| t.elapsed() >= threshold);
            if should_fire_immediately {
                state.immediate_armed = true;
                state.set_vsync_paused(true);
                // SAFETY: Waking the main run loop is always safe.
                unsafe { CFRunLoopWakeUp(CFRunLoopGetMain()) };
            } else if state.vsync_link.is_some() {
                state.set_vsync_paused(false);
            } else {
                let delay = state.frame_period;
                if !state.fallback_timer_armed {
                    state.fallback_timer_armed = true;
                    drop(state);
                    self.schedule_fallback_tick(delay);
                }
            }
        }

        #[unsafe(method(preferredFrameLatency))]
        fn preferred_frame_latency(&self) -> f32 {
            self.ivars().borrow().preferred_frame_latency
        }

        #[unsafe(method(setPreferredFrameLatency:))]
        fn set_preferred_frame_latency(&self, latency: f32) {
            self.ivars().borrow_mut().preferred_frame_latency = latency;
        }

        #[unsafe(method(invalidate))]
        fn invalidate(&self) {
            self.ivars().borrow_mut().teardown();
        }
    }
);

impl SheprdDirectMetalLink {
    fn new(
        mtm: MainThreadMarker,
        layer: Retained<AnyObject>,
        view: Option<Retained<AnyObject>>,
    ) -> Retained<Self> {
        configure_layer_low_latency(&layer);
        let frame_period = view
            .as_deref()
            .and_then(initial_frame_period_for_view)
            .unwrap_or(DEFAULT_FRAME_PERIOD);
        let this = Self::alloc(mtm).set_ivars(RefCell::new(DirectLinkState {
            layer,
            view: view.as_ref().map(Weak::from_retained),
            delegate: None,
            vsync_link: None,
            before_waiting_observer: ptr::null_mut(),
            paused: false,
            attached: false,
            invalidated: false,
            immediate_armed: false,
            fallback_timer_armed: false,
            in_delivery: false,
            last_frame_at: None,
            frame_period,
            preferred_frame_latency: 1.0,
        }));
        // SAFETY: `NSObject`'s `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn schedule_fallback_tick(&self, delay: Duration) {
        let weak_box = Box::new(Weak::from_retained(&self.retain()));
        let context = Box::into_raw(weak_box).cast::<c_void>();
        let delay_ns = i64::try_from(delay.as_nanos()).unwrap_or(16_666_667);
        let when = DispatchTime::NOW.time(delay_ns);
        // SAFETY: `fallback_tick_callback` runs on the main queue and frees `context`.
        unsafe {
            DispatchQueue::exec_after_f(
                when,
                DispatchQueue::main(),
                context,
                fallback_tick_callback,
            );
        }
    }

    fn handle_fallback_tick(&self) {
        {
            let mut state = self.ivars().borrow_mut();
            state.fallback_timer_armed = false;
            if state.invalidated || state.paused || state.in_delivery {
                return;
            }
            state.immediate_armed = false;
        }
        self.deliver_frame();
    }

    fn handle_before_waiting(&self) {
        {
            let mut state = self.ivars().borrow_mut();
            if state.invalidated || state.paused || !state.immediate_armed || state.in_delivery {
                return;
            }
            state.immediate_armed = false;
        }
        self.deliver_frame();
    }

    fn handle_vsync_tick(&self, display_link: *mut AnyObject) {
        {
            let mut state = self.ivars().borrow_mut();
            if !display_link.is_null() {
                // SAFETY: `display_link` is the live `CADisplayLink` invoking us.
                let (ts, target_ts): (f64, f64) = unsafe {
                    (
                        msg_send![display_link, timestamp],
                        msg_send![display_link, targetTimestamp],
                    )
                };
                let delta = target_ts - ts;
                if delta.is_finite() && delta > 0.0 {
                    state.frame_period =
                        Duration::from_secs_f64(delta).clamp(MIN_FRAME_PERIOD, MAX_FRAME_PERIOD);
                }
            }
            if state.invalidated || state.paused || state.in_delivery {
                state.set_vsync_paused(true);
                return;
            }
            state.immediate_armed = false;
        }
        self.deliver_frame();
    }

    fn deliver_frame(&self) {
        // Keep `self` alive even if the delegate invalidates/drops this link mid-frame.
        let _keep_alive = self.retain();
        let mtm = MainThreadMarker::from(self);

        let (layer, delegate, frame_period) = {
            let mut state = self.ivars().borrow_mut();
            if state.invalidated || state.paused || state.in_delivery {
                return;
            }
            let Some(delegate) = state.delegate.as_ref().and_then(Weak::load) else {
                state.teardown();
                return;
            };
            state.in_delivery = true;
            (state.layer.clone(), delegate, state.frame_period)
        };

        // Acquire the drawable outside the `RefCell` borrow and outside an
        // attached `CAMetalDisplayLink`, so it carries no future presentation hold.
        let delivered = autoreleasepool(|_| {
            // SAFETY: `layer` is a live `CAMetalLayer`.
            let drawable_size: CGSize = unsafe { msg_send![&*layer, drawableSize] };
            if drawable_size.width <= 0.0 || drawable_size.height <= 0.0 {
                return false;
            }
            // SAFETY: `nextDrawable` returns an autoreleased `id<CAMetalDrawable>` or nil.
            let drawable: Option<Retained<AnyObject>> = unsafe { msg_send![&*layer, nextDrawable] };
            let Some(drawable) = drawable else {
                return false;
            };
            // SAFETY: `CACurrentMediaTime` is a pure C monotonic clock query.
            let now = unsafe { CACurrentMediaTime() };
            let target = now + frame_period.as_secs_f64();
            let update = SheprdDirectMetalUpdate::new(mtm, drawable, target, target);
            // SAFETY: `delegate` conforms to `CAMetalDisplayLinkDelegate` and
            // `metal_frame` only reads `update.drawable()`.
            let _: () = unsafe {
                msg_send![
                    &*delegate,
                    metalDisplayLink: self,
                    needsUpdate: &*update
                ]
            };
            true
        });

        let mut state = self.ivars().borrow_mut();
        state.in_delivery = false;
        if state.invalidated {
            state.teardown();
            return;
        }
        if delivered {
            state.last_frame_at = Some(Instant::now());
        }
        if state.paused {
            state.immediate_armed = false;
            state.set_vsync_paused(true);
        } else if state.vsync_link.is_some() {
            // Follow-up tick (for continuous animations/scrolling or GPUI's
            // trailing idle check) runs smoothly on the display's vsync.
            state.set_vsync_paused(false);
        } else if !state.fallback_timer_armed {
            // Paced fallback when no NSView-backed CADisplayLink is available.
            state.fallback_timer_armed = true;
            let delay = state.frame_period;
            drop(state);
            self.schedule_fallback_tick(delay);
        }
    }
}

extern "C" fn fallback_tick_callback(context: *mut c_void) {
    if context.is_null() {
        return;
    }
    // SAFETY: `context` was created by `Box::into_raw(Box::new(Weak::<SheprdDirectMetalLink>))`.
    let weak = unsafe { Box::from_raw(context.cast::<Weak<SheprdDirectMetalLink>>()) };
    if let Some(link) = weak.load() {
        link.handle_fallback_tick();
    }
}

fn initial_frame_period_for_view(view: &AnyObject) -> Option<Duration> {
    // SAFETY: `view` is a live `NSView` on the main thread; `window`, `screen`,
    // and `maximumFramesPerSecond` are public AppKit properties.
    unsafe {
        let window: *mut AnyObject = msg_send![view, window];
        if window.is_null() {
            return None;
        }
        let screen: *mut AnyObject = msg_send![window, screen];
        if screen.is_null() {
            return None;
        }
        let responds: Bool = msg_send![screen, respondsToSelector: sel!(maximumFramesPerSecond)];
        if !responds.as_bool() {
            return None;
        }
        let fps: NSInteger = msg_send![screen, maximumFramesPerSecond];
        frame_period_from_fps(fps)
    }
}

fn frame_period_from_fps(fps: NSInteger) -> Option<Duration> {
    if fps <= 0 {
        return None;
    }
    Some(Duration::from_secs_f64(1.0 / (fps as f64)).clamp(MIN_FRAME_PERIOD, MAX_FRAME_PERIOD))
}

unsafe extern "C" fn release_weak_link(info: *const c_void) {
    if !info.is_null() {
        // SAFETY: `info` was created by `Box::into_raw(Box::new(Weak::<SheprdDirectMetalLink>))`.
        unsafe {
            drop(Box::from_raw(
                info.cast_mut().cast::<Weak<SheprdDirectMetalLink>>(),
            ))
        };
    }
}

unsafe extern "C" fn before_waiting_callback(
    _observer: CFRunLoopObserverRef,
    _activity: CFOptionFlags,
    info: *mut c_void,
) {
    if info.is_null() {
        return;
    }
    // SAFETY: `info` lives as long as the observer is valid on the main thread.
    let weak = unsafe { &*info.cast::<Weak<SheprdDirectMetalLink>>() };
    if let Some(link) = weak.load() {
        link.handle_before_waiting();
    }
}

fn configure_layer_low_latency(layer: &AnyObject) {
    // SAFETY: `layer` is a live `CAMetalLayer`; we verify `respondsToSelector:`
    // before invoking the public QuartzCore setter.
    let responds: Bool =
        unsafe { msg_send![layer, respondsToSelector: sel!(setDisplaySyncEnabled:)] };
    if responds.as_bool() {
        let _: () = unsafe { msg_send![layer, setDisplaySyncEnabled: Bool::NO] };
    }
}

/// Returns the layer's `GPUIView` delegate if `layer` belongs to a GPUI window.
unsafe fn gpui_view_for_layer(layer: *mut AnyObject) -> Option<Retained<AnyObject>> {
    if layer.is_null() {
        return None;
    }
    let gpui_view_cls = AnyClass::get(c"GPUIView")?;
    // SAFETY: `layer` is a live `CAMetalLayer`; `delegate` is a public `CALayer` property.
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![layer, delegate] };
    let delegate = delegate?;
    // SAFETY: `gpui_view_cls` is a live ObjC class.
    let is_gpui_view: Bool = unsafe { msg_send![&*delegate, isKindOfClass: gpui_view_cls] };
    is_gpui_view.as_bool().then_some(delegate)
}

unsafe extern "C-unwind" fn low_latency_init(
    this: *mut AnyObject,
    cmd: Sel,
    layer: *mut AnyObject,
) -> *mut AnyObject {
    if let Some(mtm) = MainThreadMarker::new()
        && let Some(view) = unsafe { gpui_view_for_layer(layer) }
        && let Some(retained_layer) = unsafe { Retained::retain(layer) }
    {
        // Consume the uninitialized `CAMetalDisplayLink` allocation per ObjC
        // `init` ownership conventions and return our direct low-latency link.
        if !this.is_null() {
            // SAFETY: `this` is the `+1` allocation passed to `initWithMetalLayer:`.
            let _: () = unsafe { msg_send![this, release] };
        }
        let direct = SheprdDirectMetalLink::new(mtm, retained_layer, Some(view));
        return Retained::into_raw(direct).cast::<AnyObject>();
    }

    let orig = ORIG_INIT.load(Ordering::Acquire);
    if orig.is_null() {
        return ptr::null_mut();
    }
    if !layer.is_null() {
        // SAFETY: `layer` is a valid `CAMetalLayer` passed to `initWithMetalLayer:`.
        configure_layer_low_latency(unsafe { &*layer });
    }
    // SAFETY: `ORIG_INIT` stores the original IMP for `-[CAMetalDisplayLink initWithMetalLayer:]`.
    let init: InitWithMetalLayerFn = unsafe { std::mem::transmute(orig) };
    let link = unsafe { init(this, cmd, layer) };
    if !link.is_null() {
        // SAFETY: `link` is a freshly initialized `CAMetalDisplayLink`, and we
        // verify `respondsToSelector:` before invoking the public macOS 14+ setter.
        let responds: Bool =
            unsafe { msg_send![link, respondsToSelector: sel!(setPreferredFrameLatency:)] };
        if responds.as_bool() {
            let _: () = unsafe { msg_send![link, setPreferredFrameLatency: 1.0_f32] };
        }
    }
    link
}

/// Installs the `CAMetalDisplayLink` low-latency hook once before GPUI opens
/// any window. Safe no-op on macOS < 14 where `CAMetalDisplayLink` does not
/// exist.
pub(crate) fn install() {
    INSTALL.call_once(|| {
        let Some(cls) = AnyClass::get(c"CAMetalDisplayLink") else {
            return;
        };
        let selector = sel!(initWithMetalLayer:);
        // SAFETY: `cls` is a live ObjC class (`CAMetalDisplayLink`) and we
        // replace the IMP atomically once at startup before any window opens.
        unsafe {
            let cls_ptr = (cls as *const AnyClass).cast_mut();
            let method = ffi::class_getInstanceMethod(cls_ptr, selector);
            if method.is_null() {
                return;
            }
            let Some(orig) = ffi::method_getImplementation(method) else {
                return;
            };
            ORIG_INIT.store(orig as *const () as *mut c_void, Ordering::Release);
            let replacement: Imp =
                std::mem::transmute::<InitWithMetalLayerFn, Imp>(low_latency_init);
            ffi::method_setImplementation(method, replacement);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_gpui_layer_uses_low_latency_metal_display_link_fallback() {
        let Some(link_cls) = AnyClass::get(c"CAMetalDisplayLink") else {
            return;
        };
        let Some(layer_cls) = AnyClass::get(c"CAMetalLayer") else {
            return;
        };
        install();
        unsafe {
            let layer: *mut AnyObject = msg_send![layer_cls, layer];
            assert!(!layer.is_null());
            let alloc: *mut AnyObject = msg_send![link_cls, alloc];
            let link: *mut AnyObject = msg_send![alloc, initWithMetalLayer: layer];
            assert!(!link.is_null());
            let latency: f32 = msg_send![link, preferredFrameLatency];
            let sync: Bool = msg_send![layer, displaySyncEnabled];
            let _: () = msg_send![link, invalidate];
            let _: () = msg_send![link, release];
            assert_eq!(latency, 1.0_f32);
            assert!(!sync.as_bool());
        }
    }

    #[test]
    fn releasing_uninitialized_metal_display_link_alloc_is_safe() {
        let Some(link_cls) = AnyClass::get(c"CAMetalDisplayLink") else {
            return;
        };
        unsafe {
            let alloc: *mut AnyObject = msg_send![link_cls, alloc];
            assert!(!alloc.is_null());
            let _: () = msg_send![alloc, release];
        }
    }

    #[test]
    fn direct_link_configures_layer_and_pauses_cleanly() {
        let Some(mtm) = MainThreadMarker::new() else {
            // Cargo test runs tests on worker threads unless `--test-threads=1`;
            // verify the helper threshold logic in that case.
            let threshold = DEFAULT_FRAME_PERIOD.mul_f64(0.85);
            assert!(threshold > Duration::from_millis(13));
            assert!(threshold < Duration::from_millis(15));
            return;
        };
        let Some(layer_cls) = AnyClass::get(c"CAMetalLayer") else {
            return;
        };
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![layer_cls, layer];
            let Some(layer) = layer else {
                panic!("CAMetalLayer");
            };
            let link = SheprdDirectMetalLink::new(mtm, layer.clone(), None);
            let sync: Bool = msg_send![&*layer, displaySyncEnabled];
            assert!(!sync.as_bool());
            let paused: Bool = msg_send![&*link, isPaused];
            assert!(!paused.as_bool());
            let _: () = msg_send![&*link, setPaused: Bool::YES];
            let paused: Bool = msg_send![&*link, isPaused];
            assert!(paused.as_bool());
            let _: () = msg_send![&*link, setPaused: Bool::NO];
            let paused: Bool = msg_send![&*link, isPaused];
            assert!(!paused.as_bool());
            let _: () = msg_send![&*link, invalidate];
            let paused: Bool = msg_send![&*link, isPaused];
            assert!(paused.as_bool());
        }
    }

    #[test]
    fn frame_period_from_fps_handles_standard_promotion_and_invalid_rates() {
        assert_eq!(frame_period_from_fps(0), None);
        assert_eq!(frame_period_from_fps(-60), None);
        assert!(frame_period_from_fps(60).is_some_and(
            |hz60| hz60 >= Duration::from_millis(16) && hz60 <= Duration::from_millis(17)
        ));
        assert!(frame_period_from_fps(120).is_some_and(
            |hz120| hz120 >= Duration::from_millis(8) && hz120 <= Duration::from_millis(9)
        ));
        assert_eq!(frame_period_from_fps(1000), Some(MIN_FRAME_PERIOD));
        assert_eq!(frame_period_from_fps(10), Some(MAX_FRAME_PERIOD));
    }
}
