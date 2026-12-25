//! A picture, or a long text, pasted into the composer. The program attaches
//! files, so what was pasted is saved to a private file of its own, named by
//! what it holds, and attached as a dropped file would be.

mod error;

pub(crate) use error::Error;

use crate::{
    SheprdWindow,
    i18n::{Localize, fl},
    window::image_source::{PreparedImage, Source},
};
use gpui::{AppContext as _, Context, Image, Window};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Whether pasted `text` meets `[chat]`'s rule for attaching as a `.txt`
/// file rather than filling the composer.
pub(crate) fn is_long_text(text: &str, chat: &crate::config::chat::ChatConfig) -> bool {
    chat.long_paste().is_some_and(|rule| rule.matches(text))
}

/// What was pasted, to be saved as a file.
enum Paste {
    Image(Image),
    Text(Arc<String>),
}

impl SheprdWindow {
    /// Saves `image` off the UI thread, then adds the file to the next
    /// prompt of the chat over `pane_id`.
    pub(super) fn attach_chat_image(
        &mut self,
        pane_id: &str,
        image: Image,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attach_pasted(pane_id, Paste::Image(image), window, cx);
    }

    /// Saves `text` to a `.txt` file off the UI thread, then adds the file
    /// to the next prompt of the chat over `pane_id`.
    pub(super) fn attach_chat_text(
        &mut self,
        pane_id: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attach_pasted(pane_id, Paste::Text(Arc::new(text)), window, cx);
    }

    /// Until it is saved the paste is pending, so a prompt sent meanwhile
    /// waits for it, and it joins only the conversation it was pasted into.
    fn attach_pasted(
        &mut self,
        pane_id: &str,
        paste: Paste,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        pane.uploading += 1;
        let target = pane.target.clone();
        let cursor = pane.session.since();
        let is_image = matches!(paste, Paste::Image(_));
        if let Paste::Text(text) = &paste
            && let Some(input) = &pane.composer
        {
            input.update(cx, |field, _| field.begin_paste(text));
        }
        let save = cx.background_spawn(async move {
            match paste {
                Paste::Image(image) => (save_image(image), None),
                Paste::Text(text) => {
                    let saved = save("pastes", "pasted-", "txt", text.as_bytes());
                    let keep = text.len() <= crate::multiline_input::MAX_HISTORY_BYTES;
                    (saved, keep.then_some(text))
                }
            }
        });
        let pane_id = pane_id.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let (saved, text) = save.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let attached = this
                    .chats
                    .pane(&pane_id)
                    .is_some_and(|pane| pane.target.same_chat(&target));
                // A chat resting while its host reconnects still counts
                // the paste as done, or it could never send again.
                let Some(pane) = this.chats.chat_mut(&target) else {
                    return;
                };
                pane.uploading = pane.uploading.saturating_sub(1);
                if !pane.is_current(&target, cursor) {
                    // Another conversation took the pane; the paste was
                    // for the one that left.
                    this.redraw_terminal(cx);
                    return;
                }
                let error = match saved {
                    Ok(path) if attached => {
                        return this.attach_chat_files_with_paste(
                            &pane_id,
                            vec![path],
                            text,
                            window,
                            cx,
                        );
                    }
                    // Nothing to copy to this computer's own chat.
                    Ok(path) if target.is_local() => {
                        return pane.receive_files(vec![path], text, cx);
                    }
                    // Its host is away: the file cannot be copied there yet.
                    Ok(_) => fl!("chat-reconnecting"),
                    Err(error) => error.localize(),
                };
                pane.error = Some(if is_image {
                    fl!("chat-image-not-attached", error = error)
                } else {
                    fl!("chat-text-not-attached", error = error)
                });
                this.redraw_terminal(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// Blocking: for a picture decodes and may transcode; writes the file.
fn save_image(image: Image) -> crate::Result<PathBuf> {
    let PreparedImage {
        bytes, extension, ..
    } = Source::Clipboard(image).prepare()?;
    save("images", "", extension, &bytes)
}

fn save(kind: &str, prefix: &str, extension: &str, bytes: &[u8]) -> crate::Result<PathBuf> {
    let root = super::page::private_folder(kind)
        .ok_or(Error::Folder)
        .map_err(super::Error::from)?;
    Ok(write(&root, prefix, extension, bytes).map_err(super::Error::from)?)
}

fn write(root: &Path, prefix: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf, Error> {
    super::page::private_dir(root).map_err(Error::Write)?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    let file = root.join(format!("{prefix}{:016x}.{extension}", hasher.finish()));
    std::fs::write(&file, bytes).map_err(Error::Write)?;
    Ok(file)
}

#[cfg(test)]
mod tests;
