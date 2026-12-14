//! What a page live in a chat message posts: how tall its content is, which
//! the message fits, and results it sends with `sheprd.send`. A result waits
//! on the page's bar, a newer one in place of an older, until the person
//! adds it to the message box (`super::super::results`): a page's script
//! may send without anyone clicking, and must not take the keyboard or fill
//! the message box by itself.

use crate::{
    SheprdWindow,
    browser::{ChatPagePost, PostedFrom, TabId},
};
use gpui::Context;

impl SheprdWindow {
    /// Applies what the chat page `id` posted. Only the local page's own
    /// frames are heard: a web page it embeds, or one it navigated to, is
    /// not.
    pub(crate) fn chat_page_posted(
        &mut self,
        id: TabId,
        body: &str,
        from: PostedFrom,
        cx: &mut Context<Self>,
    ) {
        if from != PostedFrom::Preview {
            tracing::debug!("Ignored a post from a chat page that is not local");
            return;
        }
        let Some(post) = ChatPagePost::parse(body) else {
            return;
        };
        let Some(pane) = self
            .chats
            .panes_mut()
            .find(|pane| pane.pages.iter().any(|page| page.id == id))
        else {
            return;
        };
        match post {
            ChatPagePost::Size(height) => {
                let Some(page) = pane.pages.iter_mut().find(|page| page.id == id) else {
                    return;
                };
                page.sized = true;
                let preview = !page.previewed;
                if page.fit(height) {
                    let entry = page.key.entry;
                    pane.remeasure(entry);
                    cx.notify();
                }
                if preview {
                    self.preview_chat_page(id, cx);
                }
            }
            ChatPagePost::Sent(result) => {
                if let Some(page) = pane.pages.iter_mut().find(|page| page.id == id) {
                    page.result = Some(result);
                    cx.notify();
                }
            }
        }
    }
}
