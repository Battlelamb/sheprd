//! The only script evaluated here is compiled into the app. Its data is
//! serialized, and an isolated world owns the frame guard, even on pages
//! which replace JS built-ins or DOM methods.
#![allow(unsafe_code)]
use super::{Answer, Page};
use crate::browser::{annotate::Rect, snapshot};
use block2::RcBlock;
use objc2::{
    ClassType, MainThreadMarker, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSError, NSString};
use objc2_web_kit::WKContentWorld;
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
    time::{Duration, Instant},
};
use wry::WebViewExtMacOS as _;

// Keep the same isolated world alive across stamp, capture and dispatch.
// It is separate from page scripts and other WebKit API clients.
thread_local! {
    static WORLD: OnceCell<Retained<WKContentWorld>> = const { OnceCell::new() };
}

fn isolated_world(mtm: MainThreadMarker) -> Retained<WKContentWorld> {
    // SAFETY: these public selectors ship with WKContentWorldConfiguration
    // (macOS 27). Look up the class at runtime to support earlier systems.
    // Both branches create the world on WebKit's main thread.
    unsafe {
        if let Some(class) = AnyClass::get(c"WKContentWorldConfiguration") {
            let config: Retained<AnyObject> = msg_send![class, new];
            let _: () = msg_send![&*config, setAllowAccessingClosedShadowRoots: true];
            msg_send![WKContentWorld::class(), worldWithConfiguration: &*config]
        } else {
            // i18n: data
            WKContentWorld::worldWithName(&NSString::from_str("Sheprd.LiveBrowser"), mtm)
        }
    }
}

async fn wait<T>(slot: &Cell<Option<T>>, cx: &gpui::AsyncApp) -> Result<T, Answer> {
    let start = Instant::now();
    loop {
        if let Some(value) = slot.take() {
            return Ok(value);
        }
        if start.elapsed() > Duration::from_millis(650) {
            return Err(Answer::Unavailable);
        }
        cx.background_executor()
            .timer(Duration::from_millis(6))
            .await;
    }
}

pub(super) async fn evaluate(
    page: &Page,
    origin: &str,
    frame: u64,
    action: serde_json::Value,
    cx: &gpui::AsyncApp,
) -> Result<(), Answer> {
    let view = page.web().ok_or(Answer::Ended)?;
    if !snapshot::ready(view) {
        return Err(Answer::Stale);
    }
    let mtm = MainThreadMarker::new().ok_or(Answer::Unavailable)?;
    let request = serde_json::json!({"origin":origin,"frame":frame.to_string(),"action":action});
    let script = NSString::from_str(&format!("{}({request})", include_str!("input.js")));
    let result = Rc::new(Cell::new(None));
    let slot = result.clone();
    let handler = RcBlock::new(move |object: *mut AnyObject, _: *mut NSError| {
        // SAFETY: WebKit borrows the result for this callback only. Check
        // its Objective-C type before copying any string.
        let text = unsafe { object.as_ref() }
            .and_then(|value| value.downcast_ref::<NSString>())
            .map(|value| value.to_string());
        slot.set(Some(match text.as_deref() {
            Some("ok") => Ok(()),
            Some("private") => Err(Answer::Private),
            Some("stale") => Err(Answer::Stale),
            Some("unsupported") => Err(Answer::Unavailable),
            _ => Err(Answer::Ended),
        }));
    });
    let world = WORLD.with(|slot| slot.get_or_init(|| isolated_world(mtm)).clone());
    // SAFETY: live webview and content world on the main thread. WebKit
    // retains the completion block until its single main-thread call.
    unsafe {
        view.webview()
            .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &script,
                None,
                &world,
                Some(&handler),
            );
    }
    wait(&result, cx).await?
}

pub(super) async fn capture(page: &Page, cx: &gpui::AsyncApp) -> Result<snapshot::Capture, Answer> {
    let view = page.web().ok_or(Answer::Ended)?;
    let size = page.native().bounds().size;
    if !(2.0..=4096.0).contains(&size.width)
        || !(2.0..=4096.0).contains(&size.height)
        || size.width * size.height > 6_000_000.0
    {
        return Err(Answer::Unavailable);
    }
    let result = Rc::new(Cell::new(None));
    let slot = result.clone();
    snapshot::capture(
        view,
        Rect {
            x: 0.,
            y: 0.,
            width: size.width,
            height: size.height,
        },
        false,
        move |capture| slot.set(Some(capture)),
    );
    wait(&result, cx).await?.ok_or(Answer::Unavailable)
}
