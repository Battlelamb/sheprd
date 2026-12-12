//! Credentials an agent's reply hands the owner in an interaction block
//! (`docs/rich-chat.md`), taken out before the reply reaches a guest: a
//! sign-in block's `url:` and `code:`, and a secret block's `key:` and
//! `dest:`. Every guest-facing copy of a reply, live, paged, static, or
//! drawn on a link card, is built from the projection that calls this, so
//! no guest's browser ever holds them.

use std::borrow::Cow;

use sheprd_chat_protocol::directive::{self, Directive, Interaction};

/// `text` without the private fields of its sign-in, 2FA, and secret
/// blocks; borrowed when it has none. Inside such a block a field is
/// dropped wherever it is written, after prose, under another block's
/// opening, or in a code fence, as no reader may show it; the block ends
/// where every reader ends it, at a bare `:::` outside code.
pub(super) fn private_fields(text: &str) -> Cow<'_, str> {
    if !text.contains(":::") {
        return Cow::Borrowed(text);
    }
    let mut kept = String::with_capacity(text.len());
    let mut dropped = false;
    let mut fence: Option<Fence> = None;
    let mut private = false;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        match fence {
            Some(open) if open.closes(bare) => fence = None,
            Some(_) => {}
            None if private && directive::closes(bare) => private = false,
            None => {
                fence = Fence::open(bare);
                if !private
                    && fence.is_none()
                    && let Some(Directive::Interaction { kind, .. }) = directive::line(bare)
                {
                    private = matches!(
                        kind,
                        Interaction::Oauth | Interaction::Otp | Interaction::Secret
                    );
                }
            }
        }
        if private && is_private_field(bare) {
            dropped = true;
            continue;
        }
        kept.push_str(line);
    }
    if dropped {
        Cow::Owned(kept)
    } else {
        Cow::Borrowed(text)
    }
}

/// Whether `line` sets a field that names a credential or where one goes.
fn is_private_field(line: &str) -> bool {
    line.trim()
        .split_once(':')
        .is_some_and(|(key, _)| matches!(key.trim(), "url" | "code" | "key" | "dest"))
}

/// A code fence: its marker, backtick or tilde, and how long a run of it
/// opened the fence, as Markdown readers of a reply see it.
#[derive(Clone, Copy)]
struct Fence {
    marker: char,
    length: usize,
}

impl Fence {
    /// The fence `line` opens: three or more backticks or tildes, indented
    /// by three spaces at most. A backtick run with another backtick after
    /// it is inline code, not a fence.
    fn open(line: &str) -> Option<Self> {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 {
            return None;
        }
        let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let length = trimmed.chars().take_while(|c| *c == marker).count();
        let info = &trimmed[length..];
        (length >= 3 && !(marker == '`' && info.contains('`'))).then_some(Self { marker, length })
    }

    /// Whether `line` closes the fence as the desktop chat reads it
    /// (`chat/rich/fence.rs`): at most three spaces, then at least as many
    /// of its marker, then only spaces or tabs. Reading a fence as closed
    /// where the owner's chat does not would end a private block early.
    fn closes(self, line: &str) -> bool {
        let close = line.trim_end_matches([' ', '\t', '\r', '\n']);
        let run = close.trim_start_matches(' ');
        close.len() - run.len() <= 3
            && run.chars().count() >= self.length
            && run.chars().all(|c| c == self.marker)
    }
}

#[cfg(test)]
mod tests {
    use super::private_fields;

    #[test]
    fn drops_sign_in_and_secret_fields_anywhere_in_their_blocks() {
        let reply = "Sign in to continue.\n\
            :::oauth Sign in\n\
            url: https://login.example.test/device\n\
            Open the page, then type the code.\n\
            code: ABCD-EFGH\n\
            :::\n\
            :::secret API key\n\
            key: STRIPE_KEY\n\
            dest: env-file:.env.local\n\
            Paste it here.\n\
            :::\n\
            :::otp Code\n\
            code: 123456\n\
            :::\n\
            Done.";
        let shared = private_fields(reply);
        for private in [
            "login.example.test",
            "ABCD-EFGH",
            "STRIPE_KEY",
            ".env.local",
            "123456",
        ] {
            assert!(!shared.contains(private), "{private} in {shared}");
        }
        for kept in [
            "Sign in to continue.",
            ":::oauth Sign in",
            "Open the page, then type the code.",
            "Paste it here.",
            ":::otp Code",
            "Done.",
        ] {
            assert!(shared.contains(kept), "{kept} missing from {shared}");
        }
    }

    #[test]
    fn leaves_other_blocks_code_and_prose_as_written() {
        for reply in [
            "url: https://example.test\ncode: 42",
            ":::modal Pick\nurl: https://example.test\n:::",
            "```\n:::oauth Example\ncode: shown in docs\n:::\n```",
            "~~~md\n:::secret Example\nkey: EXAMPLE\n:::\n~~~",
            ":::oauth Sign in\n:::\ncode: after the block",
        ] {
            assert!(
                matches!(private_fields(reply), std::borrow::Cow::Borrowed(text) if text == reply),
                "{reply}"
            );
        }
    }

    #[test]
    fn drops_fields_under_nested_blocks_and_in_fences_inside_a_private_block() {
        for reply in [
            ":::oauth Sign in\n```\ncode: SECRET\n```\n:::",
            ":::oauth Sign in\n~~~\nurl: https://SECRET.test\n~~~\n:::",
            ":::oauth Sign in\n:::modal Pick\ncode: SECRET\n:::",
            ":::secret Key\n:::loud\nkey: SECRET\n:::",
            ":::otp Code\n```\ncode: SECRET\n:::\nstill fenced",
            ":::oauth Sign in\n```\n    ```\n:::\ncode: SECRET\nurl: https://SECRET.test",
            ":::oauth Sign in\n```\n```x\n:::\ncode: SECRET",
        ] {
            let shared = private_fields(reply);
            assert!(!shared.contains("SECRET"), "{reply:?} -> {shared:?}");
        }
        // Once the block closes, a field is ordinary text again.
        assert!(
            private_fields(":::oauth Sign in\ncode: SECRET\n:::\ncode: shown")
                .ends_with(":::\ncode: shown")
        );
    }
}
