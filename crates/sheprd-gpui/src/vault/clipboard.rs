//! "Paste once": the secret card reads the clipboard a single time and
//! clears it at once, so the value does not linger for the next paste.

use gpui::{App, ClipboardItem};

/// The clipboard, as Paste once uses it.
pub(crate) trait Clipboard {
    fn read_text(&mut self) -> Option<String>;
    fn clear(&mut self);
}

impl Clipboard for App {
    fn read_text(&mut self) -> Option<String> {
        self.read_from_clipboard().and_then(|item| item.text())
    }

    fn clear(&mut self) {
        self.write_to_clipboard(ClipboardItem::new_string(String::new()));
    }
}

/// The clipboard's text, cleared right after reading. `None`, with the
/// clipboard left alone, when it holds no text.
pub(crate) fn paste_once(clipboard: &mut impl Clipboard) -> Option<String> {
    let text = clipboard.read_text()?;
    clipboard.clear();
    (!text.trim().is_empty()).then_some(text)
}
