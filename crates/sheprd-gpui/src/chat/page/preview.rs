//! A picture of a page live in a chat, kept as its Library preview: a page
//! has none of its own, so the rail and the Library show what it looked
//! like once a chat drew it. One is taken a moment after the page first
//! says how tall it is, while it shows, and only when the Library has a
//! page with those bytes that waits for one; a page out of view by then is
//! tried again when it shows. macOS and Linux X11 take them.

use crate::{SheprdWindow, browser::TabId};
use gpui::Context;

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::{cell::RefCell, path::Path, rc::Rc, time::Duration};

/// How long a page has to draw its fonts and pictures before its picture.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SETTLE: Duration = Duration::from_millis(800);
/// How often, and how many times, to look for WebKit's answer.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const POLL: Duration = Duration::from_millis(100);
#[cfg(any(target_os = "macos", target_os = "linux"))]
const POLLS: usize = 50;

impl SheprdWindow {
    /// Starts the previews of the chat pages among `shown` that have laid
    /// out and have none yet, such as one scrolled away while it waited.
    pub(crate) fn preview_shown_chat_pages(&mut self, shown: &[TabId], cx: &mut Context<Self>) {
        let waiting: Vec<TabId> = self
            .chats
            .panes()
            .flat_map(|pane| pane.pages.iter())
            .filter(|page| page.sized && !page.previewed && shown.contains(&page.id))
            .map(|page| page.id)
            .collect();
        for id in waiting {
            self.preview_chat_page(id, cx);
        }
    }

    /// Takes a picture of chat page `id` for its Library preview, once.
    pub(super) fn preview_chat_page(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(page) = self
            .chats
            .panes_mut()
            .flat_map(|pane| pane.pages.iter_mut())
            .find(|page| page.id == id)
        else {
            return;
        };
        if page.previewed {
            return;
        }
        page.previewed = true;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let (Some(file), Some(library)) = (
                page.file.clone(),
                cx.try_global::<crate::library::service::Service>()
                    .map(|service| service.path().to_owned()),
            ) else {
                return;
            };
            cx.spawn(async move |this, cx| {
                let wanted = cx
                    .background_executor()
                    .spawn({
                        let (file, library) = (file.clone(), library.clone());
                        async move { unshown(&file, &library) }
                    })
                    .await;
                if !wanted {
                    return;
                }
                cx.background_executor().timer(SETTLE).await;
                let landed = Rc::new(RefCell::new(None));
                let slot = landed.clone();
                let asked = this
                    .update(cx, |this, _| {
                        // A page out of view on Linux has nothing to show.
                        this.chats.presented.borrow().contains(&id)
                            && this.page_screenshot(id, move |capture| {
                                slot.replace(Some(capture));
                            })
                    })
                    .unwrap_or(false);
                if !asked {
                    // Tried again once it shows (`preview_shown_chat_pages`).
                    let _ = this.update(cx, |this, _| this.unpreview_chat_page(id));
                    return;
                }
                let mut capture = None;
                for _ in 0..POLLS {
                    if let Some(answer) = landed.borrow_mut().take() {
                        capture = answer;
                        break;
                    }
                    cx.background_executor().timer(POLL).await;
                }
                let Some(capture) = capture else {
                    return;
                };
                cx.background_executor()
                    .spawn(async move { keep(&capture, &file, &library) })
                    .await;
            })
            .detach();
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = cx;
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn unpreview_chat_page(&mut self, id: TabId) {
        if let Some(page) = self
            .chats
            .panes_mut()
            .flat_map(|pane| pane.pages.iter_mut())
            .find(|page| page.id == id)
        {
            page.previewed = false;
        }
    }
}

/// Whether the Library has a page holding `file`'s bytes without a
/// preview. Blocks.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn unshown(file: &Path, library: &Path) -> bool {
    let Ok(html) = super::read_page(file) else {
        return false;
    };
    match sheprd_library::Library::open_read_only(library) {
        Ok(Some(library)) => library.page_unshown(&html).unwrap_or(false),
        _ => false,
    }
}

/// Keeps `capture` as the preview of the pages holding `file`'s bytes.
/// Blocks.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn keep(capture: &crate::browser::PageCapture, file: &Path, library: &Path) {
    let Some(png) = crate::browser::page_png(capture) else {
        return;
    };
    let html = match super::read_page(file) {
        Ok(html) => html,
        Err(error) => {
            tracing::debug!(%error, "page preview not kept");
            return;
        }
    };
    let kept = sheprd_library::Library::open(library)
        .and_then(|mut library| library.show_page(&html, &png));
    if let Err(error) = kept {
        tracing::debug!(%error, "page preview not kept");
    }
}
