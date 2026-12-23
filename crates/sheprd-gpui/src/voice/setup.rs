//! Whether Settings > Voice holds a provider that writes down what is said.
//! The composer offers its microphone and voice mode only then, so a chat
//! never shows controls that could only answer "set up a provider". The
//! saved accounts are read off the UI thread at launch and after each save.

use gpui::{App, Global};

#[derive(Default)]
struct Setup {
    configured: bool,
    /// The latest look started. Only its answer counts: an older read may
    /// have seen the accounts before a later save or disconnect.
    asked: u64,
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
    let setup = cx.default_global::<Setup>();
    if setup.configured == configured {
        return;
    }
    setup.configured = configured;
    cx.refresh_windows();
}

/// Starts a look, making any earlier one's answer stale.
fn ask(cx: &mut App) -> u64 {
    let setup = cx.default_global::<Setup>();
    setup.asked += 1;
    setup.asked
}

/// What look `asked` found, unless a newer look has started since.
fn answer(asked: u64, configured: bool, cx: &mut App) {
    if cx.default_global::<Setup>().asked == asked {
        set(configured, cx);
    }
}

/// Looks again at the saved accounts in the background.
pub(crate) fn refresh(cx: &mut App) {
    // Tests set what was found themselves; none reads this user's files.
    if cfg!(test) {
        return;
    }
    let asked = ask(cx);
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
        cx.update(|cx| answer(asked, configured, cx));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn only_the_newest_look_decides(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            assert!(!configured(cx));
            let launch = ask(cx);
            let save = ask(cx);
            answer(save, true, cx);
            // The launch read saw the accounts before the save.
            answer(launch, false, cx);
            assert!(configured(cx));
            let disconnect = ask(cx);
            answer(save, true, cx);
            answer(disconnect, false, cx);
            assert!(!configured(cx));
        });
    }
}
