//! Temporary UI delegate while the view has no AppKit parent. Do not
//! forward popup or permission requests to the desktop while driving it.
#![allow(unsafe_code)]
use super::{Answer, Page};
use block2::DynBlock;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::NSString;
use objc2_web_kit::{WKFrameInfo, WKUIDelegate, WKWebView};
use sheprd_remote_control::control::browser_live::DialogKind;
use std::cell::RefCell;
use wry::WebViewExtMacOS as _;

type Completion = Box<dyn FnOnce(bool, Option<&str>)>;
struct Pending {
    frame: u64,
    kind: DialogKind,
    message: String,
    done: Completion,
}
pub(super) struct State {
    forward: Retained<ProtocolObject<dyn WKUIDelegate>>,
    pending: RefCell<Option<Pending>>,
}

define_class!(
    // SAFETY: NSObject subclass confined to the main thread. WebKit
    // retains neither this object nor the incoming completion blocks.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SheprdLivePageDialogs"]
    #[ivars = State]
    pub(super) struct Dialogs;

    unsafe impl NSObjectProtocol for Dialogs {}
    unsafe impl WKUIDelegate for Dialogs {
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(
            &self,
            _: &WKWebView,
            message: &NSString,
            frame: &WKFrameInfo,
            done: &DynBlock<dyn Fn()>,
        ) {
            let done = done.copy();
            self.offer(
                frame,
                DialogKind::Alert,
                message,
                Box::new(move |_, _| done.call(())),
            );
        }
        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(
            &self,
            _: &WKWebView,
            message: &NSString,
            frame: &WKFrameInfo,
            done: &DynBlock<dyn Fn(Bool)>,
        ) {
            let done = done.copy();
            self.offer(
                frame,
                DialogKind::Confirm,
                message,
                Box::new(move |yes, _| done.call((Bool::new(yes),))),
            );
        }
        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(
            &self,
            _: &WKWebView,
            message: &NSString,
            _: Option<&NSString>,
            frame: &WKFrameInfo,
            done: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            let done = done.copy();
            self.offer(
                frame,
                DialogKind::Prompt,
                message,
                Box::new(move |yes, text| {
                    let result = yes.then(|| NSString::from_str(text.unwrap_or_default()));
                    done.call((result
                        .as_deref()
                        .map_or(std::ptr::null_mut(), |s| std::ptr::from_ref(s).cast_mut()),));
                }),
            );
        }
    }
);

impl Dialogs {
    pub(super) fn attach(page: &Page) -> Option<Retained<Self>> {
        let view = page.web()?.webview();
        let mtm = MainThreadMarker::new()?;
        // SAFETY: main-thread view. Keep the old delegate alive until
        // restored, and the new delegate alive throughout the lease.
        unsafe {
            let forward = view.UIDelegate()?;
            let this = Self::alloc(mtm).set_ivars(State {
                forward,
                pending: RefCell::new(None),
            });
            let delegate: Retained<Self> = msg_send![super(this), init];
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            Some(delegate)
        }
    }

    pub(super) fn restore(&self, page: Option<&Page>) {
        if let Some(view) = page.and_then(Page::web) {
            // SAFETY: the original delegate is still retained by State.
            unsafe { view.webview().setUIDelegate(Some(&self.ivars().forward)) };
        }
        let pending = self.ivars().pending.take();
        if let Some(prompt) = pending {
            (prompt.done)(false, None)
        }
    }

    fn offer(&self, frame: &WKFrameInfo, kind: DialogKind, message: &NSString, done: Completion) {
        // SAFETY: WebKit borrows this live frame for the delegate call.
        if !unsafe { frame.isMainFrame() }
            || self.ivars().pending.borrow().is_some()
            || message.len() > 1024
        {
            done(false, None);
            return;
        }
        self.ivars().pending.replace(Some(Pending {
            frame: super::nonce(),
            kind,
            message: message.to_string(),
            done,
        }));
    }

    pub(super) fn shown(&self, origin: &str) -> Option<Answer> {
        self.ivars()
            .pending
            .borrow()
            .as_ref()
            .map(|pending| Answer::Dialog {
                frame: pending.frame,
                kind: pending.kind,
                message: pending.message.clone(),
                origin: origin.to_owned(),
            })
    }

    pub(super) fn reply(&self, frame: u64, accept: bool, text: Option<&str>) -> Answer {
        if !self
            .ivars()
            .pending
            .borrow()
            .as_ref()
            .is_some_and(|p| p.frame == frame)
        {
            return Answer::Stale;
        }
        let pending = self.ivars().pending.take();
        if let Some(p) = pending {
            (p.done)(accept, text)
        }
        Answer::Applied
    }
}
