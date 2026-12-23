//! Whether Settings > Voice holds a provider that writes down what is said.
//! The composer offers its microphone and voice mode only then, so a chat
//! never shows controls that could only answer "set up a provider". The
//! saved accounts are read off the UI thread, at launch and after each save.

use gpui::{App, Global};

#[derive(Default)]
struct Setup {
    configured: bool,
}

impl Global for Setup {}

/// Whether the last look found a transcription provider. Until the first
/// look answers, the controls stay hidden.
pub(crate) fn configured(cx: &App) -> bool {
    cx.try_global::<Setup>()
        .is_some_and(|setup| setup.configured)
}

/// Records what was found and redraws every window's composer.
pub(crate) fn set(configured: bool, cx: &mut App) {
    if cx.try_global::<Setup>().map(|setup| setup.configured) == Some(configured) {
        return;
    }
    cx.set_global(Setup { configured });
    cx.refresh_windows();
}

/// Looks again at the saved accounts in the background.
pub(crate) fn refresh(cx: &mut App) {
    // Tests set what was found themselves; none reads this user's files.
    if cfg!(test) {
        return;
    }
    let job = cx
        .background_executor()
        .spawn(async { super::transcribe::account() });
    cx.spawn(async move |cx| {
        let configured = match job.await {
            Ok(account) => account.is_some(),
            Err(error) => {
                tracing::warn!(category = "voice", %error, "could not read the voice accounts");
                false
            }
        };
        cx.update(|cx| set(configured, cx));
    })
    .detach();
}
